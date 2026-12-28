//! A schedule-started agent on the chat runtime sleeps after confirmed idle
//! and reports its conversation state, like a terminal one (#566).
use super::*;
use crate::agent_conversation_outcome::{
    ConversationActivity, ConversationAttention, ConversationOutcome,
};
use agent_runtime_transition_apply::deferred::idle::{IdleRule, IdleScan, Look, pass};
use dure_app::{
    AgentClientMessageIdV1, AgentInteractionRequestIdV1, AgentPendingRequestDraftV1,
    AgentPendingRequestKindV1, AgentPendingRequestV1, AgentTimelineActiveTurnV1,
    AgentTimelineFailureV1, AgentTimelineItemIdV1, AgentTimelineLifecycleStateV1,
    AgentTurnFailureReasonV1, AgentTurnIdV1,
};
use schedule_runtime::conversation;
use schedule_runtime::observation;

const IDLE_AFTER: Duration = Duration::from_secs(30 * 60);

/// Holds a Chat that a schedule started to the idle rule; what keeps it awake
/// is the error.
async fn rest_if_idle(
    state: &ServiceState,
    agent: &AgentIdV1,
    after: Duration,
) -> Result<(), String> {
    let rule = IdleRule {
        after,
        revision: 0,
        scheduled: true,
    };
    match conversation::look(state, agent, rule).await? {
        Look::Held(_, reason) => Err(reason),
        _ => Ok(()),
    }
}

pub(super) struct ChatAgent {
    _root: TempDir,
    pub(super) state: ServiceState,
    pub(super) agent: AgentIdV1,
    binding: AgentInteractionBindingV1,
    stops: Arc<AtomicUsize>,
}

pub(super) async fn chat_agent() -> ChatAgent {
    chat_agent_with(Some("conversation-retained")).await
}

async fn chat_agent_with(conversation: Option<&str>) -> ChatAgent {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    let agent = AgentIdV1::new("scheduled-chat-agent").unwrap();
    let provider = ProviderIdV1::new("codex").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent.clone(),
            provider_id: provider.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            display_name: "Scheduled chat".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    let (source, binding) = initialize_structured_source_with_conversation(
        &state,
        agent.clone(),
        provider,
        conversation,
    )
    .await;
    state.agent_providers =
        Arc::new(provider_extension::test_codex_structured_agent_provider_registry());
    let stops = Arc::new(AtomicUsize::new(0));
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            source.provider_id.clone(),
            Arc::new(AnsweringRuntime {
                works_on: false,
                inner: RepairableReplacementRuntime {
                    store: Arc::clone(&state.store),
                    stop_count: Arc::clone(&stops),
                    open_count: Arc::new(AtomicUsize::new(0)),
                    first_failure_kind:
                        structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::RuntimeUnavailable,
                    second_failure_kind: None,
                    succeed_on_retry: true,
                },
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    make_fixture_mutation_authority(&mut state);
    ChatAgent {
        _root: root,
        state,
        agent,
        binding,
        stops,
    }
}

fn pending(
    kind: AgentPendingRequestKindV1,
    binding: &AgentInteractionBindingV1,
) -> AgentPendingRequestV1 {
    AgentPendingRequestV1 {
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        request: AgentPendingRequestDraftV1 {
            request_id: AgentInteractionRequestIdV1::new("request-1").unwrap(),
            kind,
            turn_id: None,
            client_message_id: AgentClientMessageIdV1::new("message-1").unwrap(),
            payload: json!({}),
            created_at_ms: 40,
        },
    }
}

#[tokio::test]
async fn conversation_state_names_work_questions_failures_and_idle() {
    let chat = chat_agent().await;
    let idle = conversation::read(&chat.state, &chat.binding)
        .await
        .unwrap();
    assert_eq!(
        ConversationActivity::from_page(&idle),
        ConversationActivity {
            working: false,
            attention: ConversationAttention::None,
            quiescent: true,
            last_activity_ms: chat.binding.updated_at_ms,
            person_wait: None,
        }
    );

    let mut running = idle.clone();
    running.active_turn = Some(AgentTimelineActiveTurnV1 {
        turn_id: AgentTurnIdV1::new("turn-1").unwrap(),
        client_message_id: AgentClientMessageIdV1::new("message-1").unwrap(),
    });
    let activity = ConversationActivity::from_page(&running);
    assert!(activity.working && !activity.quiescent);
    assert_eq!(
        activity.observation(),
        json!({"activity": "working", "attention": "none"})
    );

    let mut asking = idle.clone();
    asking.pending_requests = vec![pending(AgentPendingRequestKindV1::Question, &chat.binding)];
    let activity = ConversationActivity::from_page(&asking);
    assert_eq!(
        (activity.attention, activity.quiescent),
        (ConversationAttention::InputRequired, false)
    );
    asking.pending_requests = vec![pending(
        AgentPendingRequestKindV1::Permission,
        &chat.binding,
    )];
    assert_eq!(
        ConversationActivity::from_page(&asking).attention,
        ConversationAttention::ApprovalRequired
    );

    let mut failed = idle;
    failed.latest_failure = Some(AgentTimelineFailureV1 {
        item_id: AgentTimelineItemIdV1::new("failure-1").unwrap(),
        created_at_ms: 50,
        reason: AgentTurnFailureReasonV1::ProviderError,
        user_input: None,
        held_until_ms: None,
    });
    let activity = ConversationActivity::from_page(&failed);
    assert_eq!(
        (
            activity.attention,
            activity.quiescent,
            activity.last_activity_ms
        ),
        (ConversationAttention::Error, true, 50),
        "a failed turn is idle and still counts as the newest activity"
    );
}

/// Queued input behind a login that runtime recovery could not reattach the
/// runtime on waits on that error, and only that input: nothing else in the
/// conversation changes, and it is never quiescent, so a schedule never
/// takes it for idle (#2662).
#[tokio::test]
async fn queued_input_behind_a_failed_login_waits_on_that_error() {
    let chat = chat_agent().await;
    let idle = conversation::read(&chat.state, &chat.binding)
        .await
        .unwrap();
    let login = || {
        Some(crate::runtime_login_failures::ReattachFailure {
            reason_code: "managed_provider_credential_unavailable".into(),
            check: None,
            waits_for: crate::runtime_login_failures::WaitsFor::Login,
        })
    };
    let mut queued = idle.clone();
    queued.queued_inputs.inputs = vec![dure_app::AgentQueuedInputV1 {
        client_message_id: AgentClientMessageIdV1::new("message-2").unwrap(),
        sequence: 1,
        preview: "continue the work".into(),
        notice: None,
    }];
    let before = ConversationActivity::from_page(&queued);
    assert!(before.working && !before.quiescent);

    let waiting = before.clone().waiting_on_person(&queued, login());
    assert_eq!(
        waiting,
        ConversationActivity {
            working: false,
            attention: ConversationAttention::Error,
            person_wait: Some(crate::runtime_login_failures::PersonWait {
                reason_code: "managed_provider_credential_unavailable".into(),
                check: None,
                waits_for: crate::runtime_login_failures::WaitsFor::Login,
                attention_id: "login:managed_provider_credential_unavailable:message-2".into(),
            }),
            ..before.clone()
        }
    );
    assert!(!waiting.quiescent);
    assert_eq!(
        waiting.observation(),
        json!({"activity": "waiting", "attention": "error"})
    );
    assert_eq!(
        waiting.schedule_observation(),
        json!({
            "activity": "waiting",
            "attention": "error",
            "reasonCode": "managed_provider_credential_unavailable",
        })
    );
    // Without the failure, or without input that waits, nothing changes.
    assert_eq!(before.clone().waiting_on_person(&queued, None), before);
    assert_eq!(
        ConversationActivity::from_page(&idle).waiting_on_person(&idle, login()),
        ConversationActivity::from_page(&idle)
    );
    // A person's question still outranks it.
    let mut asking = queued;
    asking.pending_requests = vec![pending(AgentPendingRequestKindV1::Question, &chat.binding)];
    let asked = ConversationActivity::from_page(&asking).waiting_on_person(&asking, login());
    assert_eq!(
        (asked.working, asked.attention, asked.person_wait),
        (false, ConversationAttention::InputRequired, None)
    );
}

/// A scheduled chat whose queued prompt waits on its own login names that
/// login beside the error in its schedule observation, so a schedule says
/// it is signed out, not that a turn failed (#2662). Only an own-login code
/// is named, and `dure wait`'s observation, whose reader takes only the
/// fields it knows, names none.
#[tokio::test]
async fn a_scheduled_chat_waiting_on_its_login_names_it_beside_the_error() {
    let chat = chat_agent().await;
    chat.state
        .agent_conversations
        .deliver_input(
            &dure_app::AgentStartTurnIntentV1 {
                schema_version: dure_app::AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: chat.binding.interaction_session_id.clone(),
                runtime: chat.binding.runtime.clone(),
                turn_id: AgentTurnIdV1::new("turn-queued").unwrap(),
                client_message_id: AgentClientMessageIdV1::new("message-queued").unwrap(),
                input: "continue the work".into(),
                requested_at_ms: chat.binding.updated_at_ms + 1,
            },
            None,
        )
        .await
        .unwrap();
    let schedule = async || {
        observation::agent_runtime(&chat.state, &chat.agent)
            .await
            .unwrap()["conversation"]
            .clone()
    };
    assert_eq!(
        schedule().await,
        json!({"activity": "working", "attention": "none"})
    );

    assert!(chat.state.agent_conversation_runtimes.keep_login_failure(
        &chat.binding,
        "codex_app_server_credential_stale",
        None
    ));
    assert_eq!(
        schedule().await,
        json!({
            "activity": "waiting",
            "attention": "error",
            "reasonCode": "codex_app_server_credential_stale",
        })
    );
    let page = conversation::read(&chat.state, &chat.binding)
        .await
        .unwrap();
    let status = ConversationOutcome::read(&page, &chat.state.agent_conversation_runtimes)
        .observation(&chat.binding, None);
    assert_eq!(
        (&status["attention"], status.get("reasonCode")),
        (&json!("error"), None),
        "{status}"
    );

    // A code that isn't an own login is never named.
    assert!(chat.state.agent_conversation_runtimes.keep_login_failure(
        &chat.binding,
        "managed_provider_recovery_required",
        None
    ));
    assert_eq!(
        schedule().await,
        json!({"activity": "waiting", "attention": "error"})
    );
}

#[tokio::test]
async fn an_idle_chat_agent_sleeps_once_and_reports_it() {
    let chat = chat_agent().await;
    assert_eq!(
        observation::agent_runtime(&chat.state, &chat.agent)
            .await
            .unwrap(),
        json!({
            "state": "unavailable",
            "errorCode": "schedule_runtime_not_native",
            "conversation": {"activity": "waiting", "attention": "none"},
        })
    );

    // Not idle for long enough yet: nothing is stopped.
    let since = Duration::from_millis(u64::try_from(now_ms().unwrap()).unwrap() * 2);
    rest_if_idle(&chat.state, &chat.agent, since).await.unwrap();
    assert_eq!(chat.stops.load(Ordering::SeqCst), 0);

    rest_if_idle(&chat.state, &chat.agent, IDLE_AFTER)
        .await
        .unwrap();
    assert_eq!(chat.stops.load(Ordering::SeqCst), 1);
    assert_eq!(
        observation::agent_runtime(&chat.state, &chat.agent).await,
        Err("schedule_runtime_sleeping")
    );

    // A sleeping agent is not stopped again.
    assert_eq!(
        rest_if_idle(&chat.state, &chat.agent, IDLE_AFTER).await,
        Err("runtime_idle_source_not_stable".to_owned())
    );
    assert_eq!(chat.stops.load(Ordering::SeqCst), 1);
}

/// The Chat's last turn stopped on an error.
async fn fail_last_turn(chat: &ChatAgent) {
    let mut conversation = child_result_delivery_tests::ChatConversation {
        binding: chat.binding.clone(),
        sequence: 0,
    };
    let rows = vec![
        conversation.lifecycle("started", AgentTimelineLifecycleStateV1::TurnStarted),
        conversation.lifecycle("failed", AgentTimelineLifecycleStateV1::TurnFailed),
    ];
    conversation.commit(&chat.state, rows).await;
}

/// #3928: with nothing set, an agent that a person started rests after a day,
/// also as a Chat. A saved `disable` keeps it awake. One whose last turn failed
/// rests too, and the list of resting ones says so.
#[tokio::test]
async fn a_chat_that_nobody_scheduled_rests_by_default() {
    for (case, rests) in [("nothing set", true), ("disabled", false), ("error", true)] {
        let chat = chat_agent().await;
        if case == "disabled" {
            let off =
                json!({"schemaVersion": 1, "expectedRevision": 0, "policy": {"mode": "disabled"}});
            let off = serde_json::from_value(off).unwrap();
            chat.state
                .runtime_idle
                .configure(&chat.state, off)
                .await
                .unwrap();
        }
        if case == "error" {
            fail_last_turn(&chat).await;
        }
        let mut scan = IdleScan::default();
        pass(&chat.state, &mut scan, IDLE_AFTER).await;
        let row = idle_row(&chat.state, &chat.agent).await;
        assert_eq!(
            chat.stops.load(Ordering::SeqCst),
            usize::from(rests),
            "{case}: {row:?}"
        );
        match case {
            "disabled" => assert_eq!(row, None),
            _ => assert_eq!(row.unwrap()["state"], "hibernate_requested"),
        }
        let body = json!({"schemaVersion": 1});
        let resting = crate::agent_runtime_resting::list(&chat.state, &body)
            .await
            .unwrap();
        let failure = (case == "error").then(|| json!({"reason": "provider_error"}));
        assert_eq!(
            resting["agents"][0].get("lastTurnFailed"),
            failure.as_ref(),
            "{case}: {resting}"
        );
        // It rests, or was just looked at: the next pass asks nothing of it.
        pass(&chat.state, &mut scan, IDLE_AFTER).await;
        assert_eq!(
            chat.stops.load(Ordering::SeqCst),
            usize::from(rests),
            "{case}"
        );
    }
}

/// #3928: after an update everybody nobody used for a day is due at once. A
/// few rest in one pass, the others in the next.
#[tokio::test]
async fn a_few_agents_rest_in_one_pass_and_none_is_left_out() {
    let chat = chat_agent().await;
    for index in 0..5 {
        let agent = AgentIdV1::new(format!("idle-chat-{index}")).unwrap();
        let provider = ProviderIdV1::new("codex").unwrap();
        let record = AgentRecordV1 {
            agent_id: agent.clone(),
            provider_id: provider.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            display_name: agent.as_str().to_owned(),
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        chat.state.store.upsert_agent(&record).await.unwrap();
        initialize_structured_source_as(
            &chat.state,
            agent,
            provider,
            Some(&format!("conversation-{index}")),
            None,
            AgentExecutionProfileV1::ProviderDefault,
            &format!("interaction-{index}"),
        )
        .await;
    }
    let mut scan = IdleScan::default();
    for rested in [4, 6, 6] {
        pass(&chat.state, &mut scan, IDLE_AFTER).await;
        assert_eq!(chat.stops.load(Ordering::SeqCst), rested);
    }
}

/// #3928: as set and read back over the wire, for that agent alone.
#[tokio::test]
async fn an_agent_kept_awake_never_sleeps_until_that_is_lifted() {
    let chat = chat_agent().await;
    let request = async |operation: &str, body: Value| {
        let mut wire = orchestration_backend_request(&chat.state, operation, "", Value::Null);
        wire.operation = operation.into();
        wire.expected.required_capabilities = vec!["agent_runtime.keep_awake.v1".into()];
        wire.body = body;
        dispatch(&chat.state, &wire).await
    };
    let set = async |agent: &str, keep: bool| {
        let body = json!({"schemaVersion": 1, "agentId": agent, "keepAwake": keep});
        request("agent_runtime.keep_awake.set", body).await
    };
    let answer = |keep: bool| json!({"schemaVersion": 1, "agentId": chat.agent, "keepAwake": keep});
    let read = json!({"schemaVersion": 1, "agentId": chat.agent});

    let before = request("agent_runtime.keep_awake.get", read.clone()).await;
    assert_eq!(before.unwrap(), answer(false));
    assert_eq!(set(chat.agent.as_str(), true).await.unwrap(), answer(true));
    let kept = request("agent_runtime.keep_awake.get", read).await;
    assert_eq!(kept.unwrap(), answer(true));
    assert_eq!(
        rest_if_idle(&chat.state, &chat.agent, IDLE_AFTER).await,
        Err("runtime_idle_kept_awake".to_owned())
    );
    // Also when a rule had read it as idle just before.
    let late = agent_runtime_transition_apply::deferred::idle::rest(
        &chat.state,
        "read-before",
        agent_runtime_transition_apply::deferred::HibernateBodyV1 {
            schema_version: 1,
            agent_id: chat.agent.clone(),
            expected_source_revision: 1,
            wake_after_stop: false,
            scheduled_work_holds: false,
            stop_background_work: false,
            stop_processes: Vec::new(),
            ended_conversation: None,
            expected_idle: None,
        },
    )
    .await;
    assert_eq!(late.unwrap_err().code, "runtime_idle_kept_awake");
    assert_eq!(chat.stops.load(Ordering::SeqCst), 0);

    let unknown = set("agent-nobody-started", true).await.unwrap_err();
    assert_eq!(
        backend_error_body(unknown)["code"],
        "agent_keep_awake_agent_not_found"
    );

    set(chat.agent.as_str(), false).await.unwrap();
    rest_if_idle(&chat.state, &chat.agent, IDLE_AFTER)
        .await
        .unwrap();
    assert_eq!(chat.stops.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_chat_agent_without_a_conversation_is_not_stopped() {
    let chat = chat_agent_with(None).await;
    assert_eq!(
        rest_if_idle(&chat.state, &chat.agent, IDLE_AFTER).await,
        Err("agent_runtime_provider_conversation_unavailable".to_owned())
    );
    assert_eq!(chat.stops.load(Ordering::SeqCst), 0);
}

/// The `dure runtime idle` row of `agent`, as JSON.
async fn idle_row(state: &ServiceState, agent: &AgentIdV1) -> Option<Value> {
    let observed = serde_json::to_value(state.runtime_idle.observe(state).await).unwrap();
    observed["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["agentId"] == json!(agent.as_str()))
        .cloned()
}

/// A Chat runtime whose provider says whether work goes on after its turn,
/// as the Claude SDK Host does for a shell still running; the rest is
/// `inner`'s.
struct AnsweringRuntime {
    /// Whether work goes on after the turn.
    works_on: bool,
    inner: RepairableReplacementRuntime,
}

impl structured_provider_runtime::StructuredProviderRuntime for AnsweringRuntime {
    fn open(
        &self,
        request: structured_provider_runtime::StructuredProviderOpenRequestV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'_, AgentInteractionBindingV1>
    {
        self.inner.open(request)
    }

    fn attach_existing<'a>(
        &'a self,
        selection: &'a AgentRuntimeSelectionV1,
        binding: &'a AgentInteractionBindingV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1>
    {
        self.inner.attach_existing(selection, binding)
    }

    fn open_replacement<'a>(
        &'a self,
        request: structured_provider_runtime::StructuredProviderOpenRequestV1,
        transition: &'a dure_app::AgentRuntimeTransitionRecordV1,
        environment: hmux_client::ProviderStateEnvironment,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1>
    {
        self.inner
            .open_replacement(request, transition, environment)
    }

    fn stop_replacement_source<'a>(
        &'a self,
        transition: &'a dure_app::AgentRuntimeTransitionRecordV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, ()> {
        self.inner.stop_replacement_source(transition)
    }

    fn retire_replacement_source<'a>(
        &'a self,
        transition: &'a dure_app::AgentRuntimeTransitionRecordV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<
        'a,
        dure_app::AgentRuntimeReplacementAuthorityV1,
    > {
        self.inner.retire_replacement_source(transition)
    }

    fn stop_current<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
    ) -> crate::structured_provider_runtime::StructuredStopFuture<'a> {
        self.inner.stop_current(binding)
    }

    fn source_activity<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<
        'a,
        Option<crate::hmux_session_inspection::AgentActivityEvidence>,
    > {
        Box::pin(async move {
            Ok(Some(
                crate::hmux_session_inspection::AgentActivityEvidence {
                    background_work: Some(self.works_on),
                    ..Default::default()
                },
            ))
        })
    }
}

/// A scheduled Chat whose provider reports background work after its turn,
/// so its schedule's idle hibernation is refused.
async fn chat_with_background_work() -> (ChatAgent, Arc<AtomicUsize>) {
    let mut chat = chat_agent().await;
    let stops = Arc::clone(&chat.stops);
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            chat.binding.provider_id.clone(),
            Arc::new(AnsweringRuntime {
                works_on: true,
                inner: RepairableReplacementRuntime {
                    store: Arc::clone(&chat.state.store),
                    stop_count: Arc::clone(&stops),
                    open_count: Arc::new(AtomicUsize::new(0)),
                    first_failure_kind:
                        structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::RuntimeUnavailable,
                    second_failure_kind: None,
                    succeed_on_retry: true,
                },
            }),
        )
        .unwrap();
    chat.state.structured_runtimes = Arc::new(runtimes);
    (chat, stops)
}

/// A scheduled Chat whose idle hibernation is refused says why in
/// `dure runtime idle`, and is not asked again on the next pass (#2554).
/// Before, the reason was dropped and it was asked every half hour.
#[tokio::test]
async fn a_refused_scheduled_chat_says_why_and_is_asked_again_later() {
    let (chat, stops) = chat_with_background_work().await;

    let refused = rest_if_idle(&chat.state, &chat.agent, IDLE_AFTER)
        .await
        .unwrap_err();
    assert_eq!(refused, "agent_background_work");
    let row = idle_row(&chat.state, &chat.agent)
        .await
        .expect("a refused scheduled Chat is listed");
    assert_eq!(row["state"], "protected");
    assert_eq!(row["reasonCode"], "agent_background_work", "{row}");

    // Asked again at once, it would be refused again; it waits instead.
    assert_eq!(
        rest_if_idle(&chat.state, &chat.agent, IDLE_AFTER).await,
        Err("agent_background_work".to_owned()),
        "a refusal that repeats waits for its backoff"
    );
    assert_eq!(stops.load(Ordering::SeqCst), 0, "nothing was stopped");
    assert!(idle_row(&chat.state, &chat.agent).await.is_some());
}

/// A scheduled Claude Chat whose conversation scheduled a recurring prompt
/// for itself is not idle (#2576): asleep, it would miss it. The schedule
/// leaves it running and says why. Before, it was hibernated and its job
/// stopped firing until a message woke it.
#[tokio::test]
async fn a_chat_with_its_own_cron_job_is_left_running_and_says_why() {
    let (_root, state, agent, stops) = claude_chat_with_its_own_cron_job().await;

    assert_eq!(
        rest_if_idle(&state, &agent, IDLE_AFTER).await,
        Err(conversation::SCHEDULED_PROMPTS_REASON.to_owned())
    );

    assert_eq!(
        stops.load(Ordering::SeqCst),
        0,
        "a Chat with its own job keeps running"
    );
    let row = idle_row(&state, &agent).await.expect("it is listed");
    assert_eq!(row["state"], "protected");
    assert_eq!(row["reasonCode"], conversation::SCHEDULED_PROMPTS_REASON);
}

/// The same Chat while its records can't be read (#3928): nothing says that
/// it scheduled no wake, so it is left running too.
#[tokio::test]
async fn a_chat_whose_records_cannot_be_read_is_left_running_and_says_why() {
    let (root, state, agent, stops) = claude_chat_with_its_own_cron_job().await;
    let records = root.path().join("accounts/claude-test/projects");
    fs::rename(records, root.path().join("records-away")).unwrap();

    let _ = rest_if_idle(&state, &agent, IDLE_AFTER).await;

    assert_eq!(stops.load(Ordering::SeqCst), 0);
    let row = idle_row(&state, &agent).await.expect("it is listed");
    assert_eq!(row["reasonCode"], "runtime_idle_records_unreadable");
}

/// An update's restart that waits for scheduled tasks reads a Chat's records
/// too, as its host reports none (#2694): it leaves this Chat running and
/// names the job, from earlier processes too. Without the field the records
/// hold nothing, and this runtime, which can't start again, refuses for its
/// own reason.
#[tokio::test]
async fn a_restart_that_waits_for_scheduled_tasks_leaves_a_chat_with_its_own_cron_job() {
    let (_root, state, agent, stops) = claude_chat_with_its_own_cron_job().await;
    let restart =
        |scheduled_work_holds| agent_runtime_transition_apply::deferred::HibernateBodyV1 {
            schema_version: 1,
            agent_id: agent.clone(),
            expected_source_revision: 1,
            expected_idle: None,
            wake_after_stop: true,
            scheduled_work_holds,
            stop_background_work: false,
            stop_processes: Vec::new(),
            ended_conversation: None,
        };
    let unheld = agent_runtime_transition_apply::deferred::hibernate(
        &state,
        "update-chat-unheld",
        restart(false),
    )
    .await
    .unwrap_err();
    assert_eq!(unheld.code, "counting_structured_runtime_unavailable");
    let refused = agent_runtime_transition_apply::deferred::hibernate(
        &state,
        "update-scheduled-chat",
        restart(true),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, "agent_runtime_source_busy");
    let details = refused.details.unwrap();
    assert_eq!(details["reasonCode"], "agent_background_work", "{details}");
    let work = &details["backgroundWork"];
    assert_eq!(work["scheduledOnly"], true, "{work}");
    assert_eq!(work["scheduled"][0]["id"], "job-1", "{work}");
    assert_eq!(stops.load(Ordering::SeqCst), 0);
    assert_eq!(
        state
            .store
            .active_agent_runtime_transition(&agent)
            .await
            .unwrap(),
        None
    );
}

/// A Claude Chat on its own account whose records name a recurring job it
/// scheduled for itself, with a runtime that counts its stops.
pub(in crate::workflow_tests) async fn claude_chat_with_its_own_cron_job()
-> (TempDir, ServiceState, AgentIdV1, Arc<AtomicUsize>) {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    let accounts = root.path().join("accounts");
    fs::create_dir_all(accounts.join("claude-test")).unwrap();
    for directory in [accounts.clone(), accounts.join("claude-test")] {
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    }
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
    let agent = AgentIdV1::new("scheduled-claude-chat").unwrap();
    let provider = ProviderIdV1::new("claude").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent.clone(),
            provider_id: provider.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            display_name: "Scheduled Claude chat".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    initialize_structured_source_on_account(
        &state,
        agent.clone(),
        provider.clone(),
        Some("conversation-cron"),
        None,
        AgentExecutionProfileV1::CredentialReference {
            reference_id: "acc-claude".into(),
            credential_generation: Some(registered.credential_generation.clone()),
        },
    )
    .await;
    // Claude's own record of the job it scheduled, as Claude Code writes it.
    let now = u64::try_from(now_ms().unwrap()).unwrap();
    let iso = |ms: u64| {
        chrono::DateTime::<chrono::Utc>::from_timestamp_millis(i64::try_from(ms).unwrap())
            .unwrap()
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    };
    let project = accounts
        .join("claude-test")
        .join("projects")
        .join("-work-project");
    fs::create_dir_all(&project).unwrap();
    let lines = [
        json!({"type": "assistant", "timestamp": iso(now - 60_000), "message": {
            "id": "message-cron", "role": "assistant", "content": [{
                "type": "tool_use", "id": "tool-cron", "name": "CronCreate",
                "input": {"cron": "* * * * *", "prompt": "Check the inbox", "recurring": true}}]}}),
        json!({"type": "user", "timestamp": iso(now - 59_000), "message": {"role": "user",
            "content": [{"type": "tool_result", "tool_use_id": "tool-cron", "content": "ok"}]},
            "toolUseResult": {"id": "job-1", "humanSchedule": "* * * * *", "recurring": true,
                "durable": false, "nextFireAt": now + 60_000}}),
    ];
    fs::write(
        project.join("conversation-cron.jsonl"),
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
    (root, state, agent, stops)
}

/// A refused scheduled Chat, listed in `dure runtime idle` with its reason.
async fn refused_chat() -> (ChatAgent, Arc<AtomicUsize>) {
    let (chat, stops) = chat_with_background_work().await;
    rest_if_idle(&chat.state, &chat.agent, IDLE_AFTER)
        .await
        .unwrap_err();
    assert!(idle_row(&chat.state, &chat.agent).await.is_some());
    (chat, stops)
}

/// A refusal is shown only while it holds: once the Chat works again, its
/// row is gone (#2554). Before, it stayed protected until a restart.
#[tokio::test]
async fn a_refusal_row_ends_when_the_chat_works_again() {
    let (chat, _) = refused_chat().await;
    chat.state
        .store
        .record_agent_turn_intent(
            &dure_app::AgentStartTurnIntentV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: chat.binding.interaction_session_id.clone(),
                runtime: chat.binding.runtime.clone(),
                turn_id: AgentTurnIdV1::new("turn-again").unwrap(),
                client_message_id: AgentClientMessageIdV1::new("message-again").unwrap(),
                input: "work again".into(),
                requested_at_ms: 20,
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(idle_row(&chat.state, &chat.agent).await, None);
}

/// Hibernated by hand, the Chat is no longer the one refused (#2554).
#[tokio::test]
async fn a_refusal_row_ends_when_the_chat_is_hibernated_by_hand() {
    let (mut chat, stops) = refused_chat().await;
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            chat.binding.provider_id.clone(),
            Arc::new(RepairableReplacementRuntime {
                store: Arc::clone(&chat.state.store),
                stop_count: Arc::clone(&stops),
                open_count: Arc::new(AtomicUsize::new(0)),
                first_failure_kind:
                    structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::RuntimeUnavailable,
                second_failure_kind: None,
                succeed_on_retry: true,
            }),
        )
        .unwrap();
    chat.state.structured_runtimes = Arc::new(runtimes);
    agent_runtime_transition_apply::deferred::hibernate(
        &chat.state,
        "by-hand",
        agent_runtime_transition_apply::deferred::HibernateBodyV1 {
            schema_version: 1,
            agent_id: chat.agent.clone(),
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
    .unwrap();
    assert_eq!(stops.load(Ordering::SeqCst), 1);
    assert_eq!(idle_row(&chat.state, &chat.agent).await, None);
}

/// Records a worktree for the Chat, beside its project checkout, that is gone.
async fn lose_worktree(chat: &ChatAgent) {
    let workspace = chat
        .state
        .store
        .workspace(&WorkspaceIdV1::new("workspace-1").unwrap())
        .await
        .unwrap()
        .unwrap();
    let worktree = std::path::Path::new(&workspace.root_path).join("removed-worktree");
    chat.state
        .store
        .upsert_workspace(&dure_app::WorkspaceRecordV1 {
            root_path: worktree.to_string_lossy().into_owned(),
            ..workspace
        })
        .await
        .unwrap();
}

/// A scheduled Chat whose own worktree was removed can't start there
/// again, so its schedule stops it for good instead of putting it to sleep
/// to be woken (#2639). Before, the hibernation was refused at once, every
/// half hour, and the Chat and its provider stayed.
#[tokio::test]
async fn a_scheduled_chat_whose_worktree_is_gone_is_stopped_not_hibernated() {
    let chat = chat_agent().await;
    lose_worktree(&chat).await;

    rest_if_idle(&chat.state, &chat.agent, IDLE_AFTER)
        .await
        .unwrap();

    // Not hibernated: a hibernation stops its source through the replacement.
    assert_eq!(chat.stops.load(Ordering::SeqCst), 0);
    assert!(matches!(
        crate::agent_runtime_projection::read_from(&chat.state.store, &chat.agent)
            .await
            .unwrap(),
        crate::agent_runtime_projection::AgentRuntimeObservedV1::Closed { .. }
    ));
    assert!(
        chat.state
            .store
            .active_agent_runtime_transition(&chat.agent)
            .await
            .unwrap()
            .is_none(),
        "it was not hibernated"
    );
}

/// One that a person started is neither stopped nor put to rest (#3928).
#[tokio::test]
async fn a_persons_chat_whose_worktree_is_gone_stays_as_it_is() {
    let chat = chat_agent().await;
    lose_worktree(&chat).await;
    let rule = IdleRule {
        after: IDLE_AFTER,
        revision: 0,
        scheduled: false,
    };
    let look = conversation::look(&chat.state, &chat.agent, rule).await;
    assert!(
        matches!(&look, Ok(Look::Held(_, reason)) if reason == "runtime_idle_folder_gone"),
        "{look:?}"
    );
    assert!(matches!(
        crate::agent_runtime_projection::read_from(&chat.state.store, &chat.agent)
            .await
            .unwrap(),
        crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable { .. }
    ));
}

/// Its folder gone, a Chat still keeps the background work it runs: the
/// schedule leaves it alone and says why, as with any busy Chat (#2639).
#[tokio::test]
async fn a_busy_scheduled_chat_whose_worktree_is_gone_is_kept() {
    let (chat, _) = chat_with_background_work().await;
    lose_worktree(&chat).await;

    assert_eq!(
        rest_if_idle(&chat.state, &chat.agent, IDLE_AFTER)
            .await
            .unwrap_err(),
        "agent_background_work"
    );
    assert!(matches!(
        crate::agent_runtime_projection::read_from(&chat.state.store, &chat.agent)
            .await
            .unwrap(),
        crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable { .. }
    ));
    let row = idle_row(&chat.state, &chat.agent)
        .await
        .expect("a refused scheduled Chat is listed");
    assert_eq!(row["reasonCode"], "agent_background_work", "{row}");
}

/// Stopped, the Chat is no longer the one refused (#2554).
#[tokio::test]
async fn a_refusal_row_ends_when_the_chat_is_stopped() {
    let (chat, _) = refused_chat().await;
    agent_runtime_close_apply::apply(
        &chat.state,
        "stop",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id: chat.agent.clone(),
        },
    )
    .await
    .unwrap();
    assert_eq!(idle_row(&chat.state, &chat.agent).await, None);
}

#[tokio::test]
async fn pull_request_follow_checks_over_the_wire_and_at_the_next_chat_turn() {
    for case in ["busy", "resting", "ended", "off"] {
        let chat = chat_agent().await;
        let state = &chat.state;
        let request = async |switch: Option<bool>| {
            let mut body = json!({"schemaVersion":1,"agentId":chat.agent});
            let suffix = if let Some(on) = switch {
                body["followChecks"] = json!(on);
                "set"
            } else {
                "get"
            };
            let mut wire = orchestration_backend_request(
                state,
                "agent_runtime.follow_checks.get",
                "",
                Value::Null,
            );
            wire.operation = format!("agent_runtime.follow_checks.{suffix}");
            wire.expected.required_capabilities = vec!["agent_runtime.follow_checks.v1".into()];
            wire.body = body;
            dispatch(state, &wire).await.unwrap()
        };
        // The Chat fixture normally has no Run. Give this wire request a branch to follow.
        let db = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(state.store.database_path())
                .foreign_keys(false),
        )
        .await
        .unwrap();
        sqlx::query("INSERT INTO agent_spawn_receipts (operation_id,idempotency_key,plan_token,state,last_sequence,receipt_json,created_at_ms,updated_at_ms)
            VALUES ('run','branch-run','plan','succeeded',1,?1,1,1)")
            .bind(json!({"plan":{"agentId":chat.agent,"request":{"worktree":{"kind":"dedicated","branch":"agent/untrusted"}}}}).to_string())
            .execute(&db).await.unwrap();
        db.close().await;
        assert_eq!(request(None).await["followChecks"], false);
        assert_eq!(request(Some(true)).await["followChecks"], true);
        crate::workflow_tests::terminal_inbox_tests::failed_checks(state, &chat.agent, "run").await;
        let failures = &state.pull_requests.observations().failures;
        match case {
            "busy" => {
                let mut existing = child_result_delivery_tests::ChatConversation {
                    binding: chat.binding.clone(),
                    sequence: 0,
                };
                let row = existing.lifecycle("started", AgentTimelineLifecycleStateV1::TurnStarted);
                existing.commit(state, vec![row]).await;
            }
            "ended" => {
                agent_runtime_close_apply::apply(
                    state,
                    "stop",
                    agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
                        schema_version: 1,
                        agent_id: chat.agent.clone(),
                    },
                )
                .await
                .unwrap();
            }
            "resting" => rest_if_idle(state, &chat.agent, IDLE_AFTER).await.unwrap(),
            _ => {}
        }
        let queued = async || {
            conversation::read(state, &chat.binding)
                .await
                .unwrap()
                .queued_inputs
                .inputs
                .len()
        };
        failures.pass(state).await.unwrap();
        failures.pass(state).await.unwrap();
        let status = state
            .store
            .check_delivery("https://github.com/example/app/pull/12", &"a".repeat(40))
            .await
            .unwrap()
            .unwrap();
        match case {
            "busy" => {
                assert_eq!(status, "waiting");
                assert_eq!(queued().await, 0);
            }
            "ended" => {
                assert_eq!(status, "unavailable");
                assert_eq!(queued().await, 0);
            }
            _ => {
                assert_eq!(status, "queued");
                assert_eq!(queued().await, 1);
                assert_eq!(request(Some(false)).await["followChecks"], false);
                failures.pass(state).await.unwrap();
                assert_eq!(queued().await, 0);
            }
        }
    }
}

const CHECK_URL: &str = "https://github.com/example/app/pull/12";

async fn sleeping_follower() -> (ChatAgent, [dure_app::PullRequestEventV1; 2]) {
    let chat = chat_agent().await;
    chat.state
        .store
        .follow_checks(&chat.agent, true)
        .await
        .unwrap();
    let events =
        crate::workflow_tests::terminal_inbox_tests::failed_checks(&chat.state, &chat.agent, "run")
            .await;
    rest_if_idle(&chat.state, &chat.agent, IDLE_AFTER)
        .await
        .unwrap();
    (chat, events)
}

impl ChatAgent {
    async fn check_queue(&self) -> Vec<AgentClientMessageIdV1> {
        conversation::read(&self.state, &self.binding)
            .await
            .unwrap()
            .queued_inputs
            .inputs
            .into_iter()
            .map(|input| input.client_message_id)
            .collect()
    }
    async fn check_pass(&self) {
        self.state
            .pull_requests
            .observations()
            .failures
            .pass(&self.state)
            .await
            .unwrap();
    }
    async fn check_status(&self) -> String {
        self.state
            .store
            .check_delivery(CHECK_URL, &"a".repeat(40))
            .await
            .unwrap()
            .unwrap()
    }
    async fn restart_for_checks(&mut self) {
        self.state.store.close().await;
        let (mut next, _) =
            reopen_fixture_service_state(&self.state, self.state.store.database_path()).await;
        make_fixture_mutation_authority(&mut next);
        self.state = next;
    }
}

async fn queued_check_after_change(change: &str) {
    let (mut chat, events) = sleeping_follower().await;
    let branches = [events[0].pull_request.head_branch.clone()];
    chat.check_pass().await;
    let before = chat.check_queue().await;
    assert_eq!(before.len(), 1);
    let mut other = events.clone();
    match change {
        "off" => chat
            .state
            .store
            .follow_checks(&chat.agent, false)
            .await
            .unwrap(),
        "refused" => chat
            .state
            .pull_requests
            .observations()
            .failures
            .refused("/work", &branches, false),
        "restart" | "unknown" => {
            chat.restart_for_checks().await;
            if change == "unknown" {
                chat.state.pull_requests.observations().failures.observe(
                    "/another",
                    &branches,
                    &[],
                    &[],
                    0,
                );
            }
        }
        "person" => chat
            .state
            .agent_conversations
            .cancel_queued(&dure_app::AgentCancelQueuedTurnV1 {
                schema_version: 1,
                interaction_session_id: chat.binding.interaction_session_id.clone(),
                client_message_id: before[0].clone(),
                notice_revision: None,
            })
            .await
            .unwrap(),
        _ => {
            let dir = if change == "clone" {
                "/other-clone"
            } else {
                "/work"
            };
            if change == "close" {
                other[1].checks = None;
                other[1].kind = dure_app::PullRequestEventKindV1::Closed;
            } else {
                other[1].checks.as_mut().unwrap().state =
                    dure_app::PullRequestCheckStateV1::Running;
            }
            chat.state.pull_requests.observations().failures.observe(
                dir,
                &branches,
                &other,
                &[],
                0,
            );
        }
    }
    chat.check_pass().await;
    let unknown = matches!(change, "unknown" | "restart" | "refused");
    if unknown {
        assert_eq!(chat.check_queue().await, before);
    } else {
        assert!(chat.check_queue().await.is_empty());
    }
    if change == "off" {
        chat.state
            .store
            .follow_checks(&chat.agent, true)
            .await
            .unwrap();
    }
    if change == "close" {
        other[1].kind = dure_app::PullRequestEventKindV1::Reopened;
        chat.state.pull_requests.observations().failures.observe(
            "/work",
            &branches,
            &other,
            &[],
            0,
        );
    }
    chat.restart_for_checks().await;
    chat.state
        .pull_requests
        .observations()
        .failures
        .observe("/work", &branches, &events, &[], 0);
    chat.check_pass().await;
    chat.check_pass().await;
    let after = chat.check_queue().await;
    if change == "person" {
        assert!(after.is_empty());
        assert_eq!(chat.check_status().await, "cancelled");
    } else if unknown {
        assert_eq!(after, before);
    } else {
        assert_eq!(after.len(), 1);
        assert_ne!(after, before);
    }
}

#[tokio::test]
async fn pull_request_chat_waits_across_restart() {
    queued_check_after_change("restart").await;
}
#[tokio::test]
async fn pull_request_chat_waits_while_only_another_repository_answered() {
    queued_check_after_change("unknown").await;
}
#[tokio::test]
async fn pull_request_chat_follows_again_after_a_rerun() {
    queued_check_after_change("rerun").await;
}
#[tokio::test]
async fn pull_request_chat_follows_again_after_a_reopening() {
    queued_check_after_change("close").await;
}
#[tokio::test]
async fn pull_request_chat_follows_again_after_switching_off_and_on() {
    queued_check_after_change("off").await;
}
#[tokio::test]
async fn pull_request_chat_respects_personal_cancellation() {
    queued_check_after_change("person").await;
}
#[tokio::test]
async fn pull_request_chat_obeys_the_latest_clone() {
    queued_check_after_change("clone").await;
}

#[tokio::test]
async fn pull_request_chat_reservation_ends_as_uncertain_on_withdrawal() {
    let (chat, _) = sleeping_follower().await;
    chat.check_pass().await;
    crate::workflow_tests::deliver_input_tests::reserve_for_withdrawal(
        &chat.state,
        &chat.binding,
        false,
    )
    .await;
    chat.state
        .store
        .follow_checks(&chat.agent, false)
        .await
        .unwrap();
    chat.check_pass().await;
    assert_eq!(chat.check_status().await, "uncertain");
    assert!(
        chat.state
            .store
            .queued_check_deliveries()
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn pull_request_chat_queue_survives_a_failed_lookup_and_is_still_withdrawable() {
    for status in ["retry", "unavailable"] {
        let (chat, _) = sleeping_follower().await;
        chat.check_pass().await;
        let store = &chat.state.store;
        store
            .record_check_delivery(&chat.agent, CHECK_URL, &"a".repeat(40), status)
            .await
            .unwrap();
        store.follow_checks(&chat.agent, false).await.unwrap();
        chat.check_pass().await;
        assert!(chat.check_queue().await.is_empty(), "{status}");
    }
}

#[tokio::test]
async fn pull_request_chat_marks_the_queue_before_a_crash_after_handoff() {
    for with_review in [false, true] {
        let (mut chat, _) = sleeping_follower().await;
        if with_review {
            use crate::pull_requests::tests::{observe_reviews, review};
            observe_reviews(&chat.state, json!([review(1, "COMMENTED")]), "OPEN").await;
        }
        let db = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new().filename(chat.state.store.database_path()),
        )
        .await
        .unwrap();
        sqlx::query("CREATE TRIGGER lose_receipt BEFORE UPDATE ON pull_request_deliveries WHEN EXISTS(SELECT 1 FROM agent_queued_turns WHERE state='queued') BEGIN SELECT RAISE(ABORT,'lost receipt'); END").execute(&db).await.unwrap();
        let _ = chat
            .state
            .pull_requests
            .observations()
            .failures
            .pass(&chat.state)
            .await;
        assert_eq!(chat.check_queue().await.len(), 1);
        sqlx::query("DROP TRIGGER lose_receipt")
            .execute(&db)
            .await
            .unwrap();
        db.close().await;
        chat.restart_for_checks().await;
        chat.state
            .store
            .follow_checks(&chat.agent, false)
            .await
            .unwrap();
        chat.check_pass().await;
        assert!(chat.check_queue().await.is_empty());
    }
}

#[tokio::test]
async fn pull_request_chat_removal_clears_a_pending_delivery_in_the_pass() {
    let (chat, _) = sleeping_follower().await;
    chat.check_pass().await;
    let body = crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
        schema_version: 1,
        agent_id: chat.agent.clone(),
    };
    crate::agent_runtime_remove_apply::apply(&chat.state, "remove", body)
        .await
        .unwrap();
    chat.check_pass().await;
    assert!(!chat.state.store.follows_checks(&chat.agent).await.unwrap());
    assert!(
        chat.state
            .store
            .queued_check_deliveries()
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(chat.check_status().await, "withdrawn");
    let db = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(chat.state.store.database_path()),
    )
    .await
    .unwrap();
    let attempt: i64 = sqlx::query_scalar("SELECT attempt FROM pull_request_deliveries")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(attempt, 1, "Dure retired the cancelled input ID");
    assert!(
        chat.state
            .store
            .check_recipient(CHECK_URL, &"a".repeat(40), None)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn pull_request_chat_replacement_cannot_withdraw() {
    let (chat, _) = sleeping_follower().await;
    chat.check_pass().await;
    chat.state
        .store
        .follow_checks(&chat.agent, false)
        .await
        .unwrap();
    let mut next = chat.state.descriptor.clone();
    next.generation = random_generation().unwrap();
    write_descriptor(&chat.state.canonical_descriptor_path, &next).unwrap();
    chat.check_pass().await;
    assert_eq!(chat.check_queue().await.len(), 1);
}

#[tokio::test]
async fn pull_request_chat_waits_after_github_refuses_the_poll() {
    queued_check_after_change("refused").await;
}

#[tokio::test]
async fn pull_request_chat_one_bad_receipt_does_not_block_another_agent() {
    let (chat, _) = sleeping_follower().await;
    let state = &chat.state;
    let store = &state.store;
    let other = AgentIdV1::new("unavailable-agent").unwrap();
    store
        .record_check_delivery(
            &other,
            "https://github.com/example/app/pull/1",
            &"b".repeat(40),
            "queued",
        )
        .await
        .unwrap();
    let db = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(store.database_path()),
    )
    .await
    .unwrap();
    sqlx::query("CREATE TRIGGER bad_receipt BEFORE UPDATE ON pull_request_deliveries WHEN NEW.agent_id='unavailable-agent' BEGIN SELECT RAISE(ABORT,'broken row'); END").execute(&db).await.unwrap();
    chat.check_pass().await;
    assert_eq!(chat.check_queue().await.len(), 1);
    store.follow_checks(&chat.agent, false).await.unwrap();
    chat.check_pass().await;
    assert!(chat.check_queue().await.is_empty());
}

#[tokio::test]
async fn pull_request_chat_a_person_cancelled_before_switching_off() {
    let (chat, _) = sleeping_follower().await;
    chat.check_pass().await;
    chat.state
        .agent_conversations
        .cancel_queued(&dure_app::AgentCancelQueuedTurnV1 {
            schema_version: 1,
            interaction_session_id: chat.binding.interaction_session_id.clone(),
            client_message_id: chat.check_queue().await.remove(0),
            notice_revision: None,
        })
        .await
        .unwrap();
    chat.state
        .store
        .follow_checks(&chat.agent, false)
        .await
        .unwrap();
    chat.check_pass().await;
    assert_eq!(chat.check_status().await, "cancelled");
    chat.state
        .store
        .follow_checks(&chat.agent, true)
        .await
        .unwrap();
    chat.check_pass().await;
    assert!(chat.check_queue().await.is_empty());
}

impl ChatAgent {
    async fn checks_db(&self) -> sqlx::SqlitePool {
        sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(self.state.store.database_path())
                .foreign_keys(false),
        )
        .await
        .unwrap()
    }
}

async fn check_queue_after_watch(merged: bool) {
    let (mut chat, events) = sleeping_follower().await;
    chat.check_pass().await;
    assert_eq!(chat.check_queue().await.len(), 1);
    if merged {
        let pr = &events[0];
        chat.state
            .store
            .record_pull_request_events(&[dure_app::PullRequestEventV1::observed(
                dure_app::PullRequestEventKindV1::Merged,
                pr.pull_request.clone(),
                pr.subject.clone(),
                3,
                3,
            )])
            .await
            .unwrap();
    }
    chat.restart_for_checks().await;
    if !merged {
        // Opening the store rebuilds the receipt projection from spawn events.
        // Supply this Chat's missing Run after that rebuild.
        let db = chat.checks_db().await;
        sqlx::query("INSERT INTO agent_spawn_receipts (operation_id,idempotency_key,plan_token,state,last_sequence,receipt_json,created_at_ms,updated_at_ms)
            VALUES ('run','branch-run','plan','succeeded',1,?1,1,1)")
            .bind(json!({"plan":{"agentId":chat.agent,"request":{"worktree":{"kind":"dedicated","branch":"agent/untrusted"}}}}).to_string())
            .execute(&db).await.unwrap();
        db.close().await;
        assert_eq!(
            chat.state.store.queued_check_deliveries().await.unwrap()[0].5,
            Some(1)
        );
    }
    chat.check_pass().await;
    assert_eq!(chat.check_status().await, "withdrawn");
    assert!(chat.check_queue().await.is_empty());
}

#[tokio::test]
async fn pull_request_queued_at_merge_is_withdrawn_after_restart() {
    check_queue_after_watch(true).await;
}

#[tokio::test]
async fn pull_request_queued_when_the_watch_expires_is_withdrawn_after_restart() {
    check_queue_after_watch(false).await;
}

#[tokio::test]
async fn pull_request_taken_while_unknown_stays_told_when_the_conversation_changes() {
    let (mut chat, events) = sleeping_follower().await;
    chat.check_pass().await;
    chat.restart_for_checks().await;
    accept_queued_input(&chat, vec![]).await;
    assert!(chat.check_queue().await.is_empty());
    chat.check_pass().await;
    assert_eq!(chat.check_status().await, "told");
    // The next recipient has no record of the original conversation's input.
    let db = chat.checks_db().await;
    sqlx::query("DELETE FROM agent_interaction_sessions")
        .execute(&db)
        .await
        .unwrap();
    db.close().await;
    let failures = &chat.state.pull_requests.observations().failures;
    failures.observe(
        "/work",
        &[events[0].pull_request.head_branch.clone()],
        &events,
        &[],
        0,
    );
    assert!(
        failures
            .pending(&chat.state.store)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn pull_request_cancellation_survives_losing_the_withdrawal_receipt() {
    let (mut chat, events) = sleeping_follower().await;
    chat.check_pass().await;
    let before = chat.check_queue().await;
    let db = chat.checks_db().await;
    sqlx::query("CREATE TRIGGER lose_withdrawal BEFORE UPDATE ON pull_request_deliveries WHEN NEW.state='withdrawn' BEGIN SELECT RAISE(ABORT,'lost receipt'); END").execute(&db).await.unwrap();
    chat.state
        .store
        .follow_checks(&chat.agent, false)
        .await
        .unwrap();
    chat.check_pass().await;
    assert!(chat.check_queue().await.is_empty());
    sqlx::query("DROP TRIGGER lose_withdrawal")
        .execute(&db)
        .await
        .unwrap();
    db.close().await;
    chat.restart_for_checks().await;
    chat.state
        .store
        .follow_checks(&chat.agent, true)
        .await
        .unwrap();
    chat.state.pull_requests.observations().failures.observe(
        "/work",
        &[events[0].pull_request.head_branch.clone()],
        &events,
        &[],
        0,
    );
    chat.check_pass().await;
    let after = chat.check_queue().await;
    assert_eq!(after.len(), 1);
    assert_ne!(before, after);
}

#[tokio::test]
async fn pull_request_startup_pass_waits_for_mutation_authority() {
    let (chat, _) = sleeping_follower().await;
    chat.check_pass().await;
    chat.state
        .store
        .follow_checks(&chat.agent, false)
        .await
        .unwrap();
    let state = Arc::new(chat.state);
    let mut next = state.descriptor.clone();
    next.generation = random_generation().unwrap();
    write_descriptor(&state.canonical_descriptor_path, &next).unwrap();
    tokio::time::pause();
    let worker = tokio::spawn(crate::pull_requests::follow::run_loop(state.clone()));
    tokio::task::yield_now().await;
    write_descriptor(&state.canonical_descriptor_path, &state.descriptor).unwrap();
    tokio::time::advance(Duration::from_secs(31)).await;
    tokio::time::resume();
    let result = tokio::time::timeout(Duration::from_secs(2), async {
        while !state
            .store
            .queued_check_deliveries()
            .await
            .unwrap()
            .is_empty()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    worker.abort();
    result.unwrap();
}

#[tokio::test]
async fn pull_request_cannot_follow_the_default_branch_known_to_the_observer() {
    let chat = chat_agent().await;
    let db = chat.checks_db().await;
    sqlx::query("INSERT INTO agent_spawn_receipts (operation_id,idempotency_key,plan_token,state,last_sequence,receipt_json,created_at_ms,updated_at_ms)
            VALUES ('run','branch-run','plan','succeeded',1,?1,1,1)")
        .bind(json!({"plan":{"agentId":chat.agent,"request":{"worktree":{"kind":"existing_checkout","branch":"main"}}},
            "checkoutRegistration":{"instance":{"gitCommonDir":"/app/.git"}}}).to_string())
        .execute(&db).await.unwrap();
    db.close().await;
    crate::pull_requests::tests::observe_default_branch(chat.state.pull_requests.observations())
        .await;
    let mut wire = orchestration_backend_request(
        &chat.state,
        "agent_runtime.follow_checks.set",
        "",
        Value::Null,
    );
    wire.operation = "agent_runtime.follow_checks.set".into();
    wire.expected.required_capabilities = vec!["agent_runtime.follow_checks.v1".into()];
    wire.body = json!({"schemaVersion":1,"agentId":chat.agent,"followChecks":true});
    let error = dispatch(&chat.state, &wire).await.unwrap_err();
    assert_eq!(error.code, "agent_follow_checks_no_branch");
    assert_eq!(error.message, "This agent has no branch to follow.");
    assert!(!chat.state.store.follows_checks(&chat.agent).await.unwrap());
}

#[tokio::test]
async fn pull_request_review_survives_push_and_restart_until_dismissal_close_merge_or_off() {
    use crate::pull_requests::tests::{observe_reviews, review};
    for change in ["DISMISSED", "CLOSED", "MERGED", "off"] {
        let (mut chat, _) = sleeping_follower().await;
        let feedback = json!([review(11, "COMMENTED")]);
        observe_reviews(&chat.state, feedback.clone(), "OPEN").await;
        chat.check_pass().await;
        let before = chat.check_queue().await;
        assert_eq!(before.len(), 1);
        chat.restart_for_checks().await;
        for (reviews, state) in [(Value::Null, "OPEN"), (feedback.clone(), "PUSH")] {
            observe_reviews(&chat.state, reviews, state).await;
            chat.check_pass().await;
            assert_eq!(chat.check_queue().await, before);
        }
        match change {
            "off" => chat
                .state
                .store
                .follow_checks(&chat.agent, false)
                .await
                .unwrap(),
            "DISMISSED" => {
                observe_reviews(&chat.state, json!([review(11, "DISMISSED")]), "OPEN").await
            }
            state => observe_reviews(&chat.state, feedback, state).await,
        }
        chat.check_pass().await;
        assert!(chat.check_queue().await.is_empty(), "{change}");
    }
}

#[tokio::test]
async fn pull_request_review_waits_for_a_working_agent_and_never_starts_an_ended_agent() {
    use crate::pull_requests::tests::{observe_reviews, review};
    for ended in [false, true] {
        let chat = chat_agent().await;
        let state = &chat.state;
        state.store.follow_checks(&chat.agent, true).await.unwrap();
        crate::workflow_tests::terminal_inbox_tests::failed_checks(state, &chat.agent, "run").await;
        observe_reviews(state, json!([review(1, "COMMENTED")]), "OPEN").await;
        if ended {
            agent_runtime_close_apply::apply(
                state,
                "stop",
                agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
                    schema_version: 1,
                    agent_id: chat.agent.clone(),
                },
            )
            .await
            .unwrap();
        } else {
            let mut existing = child_result_delivery_tests::ChatConversation {
                binding: chat.binding.clone(),
                sequence: 0,
            };
            let row = existing.lifecycle("started", AgentTimelineLifecycleStateV1::TurnStarted);
            existing.commit(state, vec![row]).await;
        }
        chat.check_pass().await;
        assert!(chat.check_queue().await.is_empty());
        assert_eq!(
            state
                .store
                .check_delivery(CHECK_URL, "reviews:1")
                .await
                .unwrap()
                .as_deref(),
            Some(if ended { "unavailable" } else { "waiting" })
        );
    }
}

#[tokio::test]
async fn pull_request_dismissing_one_review_replaces_a_batch_with_the_others() {
    use crate::pull_requests::tests::{observe_reviews, review};
    let (chat, _) = sleeping_follower().await;
    let first = review(1, "CHANGES_REQUESTED");
    let second = review(2, "COMMENTED");
    observe_reviews(&chat.state, json!([first, second]), "OPEN").await;
    chat.check_pass().await;
    let before = chat.check_queue().await;
    assert_eq!(before.len(), 1);
    observe_reviews(&chat.state, json!([review(1, "DISMISSED"), second]), "OPEN").await;
    chat.check_pass().await;
    chat.check_pass().await;
    let after = chat.check_queue().await;
    assert_eq!(after.len(), 1);
    assert_ne!(before, after);
    let due = chat
        .state
        .pull_requests
        .observations()
        .failures
        .pending(&chat.state.store)
        .await
        .unwrap();
    assert_eq!(due.len(), 1);
    assert!(due[0].message().markdown.contains("#pullrequestreview-2"));
    assert!(!due[0].message().markdown.contains("#pullrequestreview-1"));
}

#[tokio::test]
async fn pull_request_waiting_batch_regroups_after_switch_off_and_on() {
    use crate::pull_requests::tests::{observe_reviews, review};
    let (chat, _) = sleeping_follower().await;
    let store = &chat.state.store;
    let mut comment = review(2, "COMMENTED");
    comment["submittedAt"] = json!("2020-01-01T00:00:00Z");
    let mut request = review(1, "CHANGES_REQUESTED");
    request["submittedAt"] = comment["submittedAt"].clone();
    let db = chat.checks_db().await;
    sqlx::query("UPDATE pull_request_review_starts SET since_ms=1")
        .execute(&db)
        .await
        .unwrap();
    db.close().await;
    observe_reviews(&chat.state, json!([request, comment]), "OPEN").await;
    let failures = &chat.state.pull_requests.observations().failures;
    let due = failures.pending(store).await.unwrap();
    assert_eq!(
        due[0]
            .message()
            .markdown
            .matches("#pullrequestreview-")
            .count(),
        2
    );
    due[0].record(&chat.state, "waiting").await.unwrap();
    store.follow_checks(&chat.agent, false).await.unwrap();
    store.follow_checks(&chat.agent, true).await.unwrap();
    let due = failures.pending(store).await.unwrap();
    assert_eq!(due.len(), 1);
    assert!(due[0].message().markdown.contains("#pullrequestreview-1"));
    assert!(!due[0].message().markdown.contains("#pullrequestreview-2"));
}

#[tokio::test]
async fn pull_request_waiting_review_survives_falling_off_the_page() {
    use crate::pull_requests::tests::{observe_reviews, review};
    let (chat, _) = sleeping_follower().await;
    let state = &chat.state;
    let failures = &state.pull_requests.observations().failures;
    observe_reviews(state, json!([review(1, "COMMENTED")]), "OPEN").await;
    let due = failures.pending(&state.store).await.unwrap();
    due[0].record(state, "waiting").await.unwrap();
    let mut outside = review(2, "COMMENTED");
    outside["authorCanPushToRepository"] = json!(false);
    outside["authorAssociation"] = json!("NONE");
    observe_reviews(state, json!([outside]), "OPEN").await;
    let due = failures.pending(&state.store).await.unwrap();
    assert_eq!(due.len(), 1);
    assert!(due[0].message().markdown.contains("#pullrequestreview-1"));
    observe_reviews(state, json!([review(1, "DISMISSED")]), "OPEN").await;
    assert!(failures.pending(&state.store).await.unwrap().is_empty());
}

#[tokio::test]
async fn pull_request_unreachable_agent_records_failed_checks_before_reviews() {
    use crate::pull_requests::tests::{observe_reviews, review};
    let (chat, _) = sleeping_follower().await;
    observe_reviews(&chat.state, json!([review(1, "COMMENTED")]), "FAILURE").await;
    agent_runtime_close_apply::apply(
        &chat.state,
        "stop",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id: chat.agent.clone(),
        },
    )
    .await
    .unwrap();
    chat.check_pass().await;
    assert_eq!(
        chat.state
            .store
            .check_delivery(CHECK_URL, &"c".repeat(40))
            .await
            .unwrap()
            .as_deref(),
        Some("unavailable")
    );
}

#[tokio::test]
async fn pull_request_approval_after_switch_on_withdraws_a_queued_standing_request() {
    use crate::pull_requests::tests::{observe_reviews, review};
    let (chat, _) = sleeping_follower().await;
    let mut request = review(1, "CHANGES_REQUESTED");
    request["submittedAt"] = json!("2020-01-01T00:00:00Z");
    observe_reviews(&chat.state, json!([request]), "OPEN").await;
    chat.check_pass().await;
    assert_eq!(chat.check_queue().await.len(), 1);
    let mut approval = review(2, "APPROVED");
    approval["author"] = request["author"].clone();
    observe_reviews(&chat.state, json!([request, approval]), "OPEN").await;
    chat.check_pass().await;
    assert!(chat.check_queue().await.is_empty());
    assert!(
        chat.state
            .pull_requests
            .observations()
            .failures
            .pending(&chat.state.store)
            .await
            .unwrap()
            .is_empty()
    );
}

async fn finish_queued_turn(chat: &ChatAgent) {
    let completed = dure_app::AgentTimelineItemBodyV1::Lifecycle {
        state: AgentTimelineLifecycleStateV1::TurnCompleted,
        detail: None,
    };
    accept_queued_input(chat, vec![completed]).await;
}

async fn accept_queued_input(chat: &ChatAgent, rows: Vec<dure_app::AgentTimelineItemBodyV1>) {
    let mut answer = crate::workflow_tests::deliver_input_tests::reserve_for_withdrawal(
        &chat.state,
        &chat.binding,
        false,
    )
    .await;
    answer.state = dure_app::AgentTurnEffectStateV1::Accepted;
    answer.provider_receipt = Some(json!({"accepted":true}));
    chat.state
        .store
        .complete_agent_turn_effect_with_admission(
            &answer,
            Some(dure_app::AgentTurnAdmission { retry: false, rows }),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn pull_request_a_second_request_by_the_same_person_keeps_the_first_queued() {
    use crate::pull_requests::tests::{later_decision, observe_reviews, review};
    let (chat, _) = sleeping_follower().await;
    let first = review(1, "CHANGES_REQUESTED");
    observe_reviews(&chat.state, json!([first]), "OPEN").await;
    chat.check_pass().await;
    let before = chat.check_queue().await;
    assert_eq!(before.len(), 1);
    let second = later_decision(2, "CHANGES_REQUESTED");
    observe_reviews(&chat.state, json!([first, second]), "OPEN").await;
    chat.check_pass().await;
    assert_eq!(chat.check_queue().await.first(), before.first());
    for key in ["reviews:1", "reviews:2"] {
        finish_queued_turn(&chat).await;
        chat.check_pass().await;
        assert_eq!(
            chat.state
                .store
                .check_delivery(CHECK_URL, key)
                .await
                .unwrap()
                .as_deref(),
            Some("told")
        );
    }
    assert!(chat.check_queue().await.is_empty());
}

#[tokio::test]
async fn pull_request_approval_after_a_request_was_told_sends_nothing_more() {
    use crate::pull_requests::tests::{later_decision, observe_reviews, review};
    let (chat, _) = sleeping_follower().await;
    let request = review(1, "CHANGES_REQUESTED");
    observe_reviews(&chat.state, json!([request]), "OPEN").await;
    chat.check_pass().await;
    finish_queued_turn(&chat).await;
    chat.check_pass().await;
    let approval = later_decision(2, "APPROVED");
    observe_reviews(&chat.state, json!([request, approval]), "OPEN").await;
    chat.check_pass().await;
    assert!(chat.check_queue().await.is_empty());
    assert_eq!(
        chat.state.store.review_batches(CHECK_URL).await.unwrap(),
        [("reviews:1".into(), "told".into(), 0)]
    );
}

#[tokio::test]
async fn pull_request_queued_for_a_released_claim_is_withdrawn_after_restart() {
    let mut chat = chat_agent().await;
    let store = &chat.state.store;
    store.follow_checks(&chat.agent, true).await.unwrap();
    let pr = dure_app::PullRequestEventV1::observed(
        dure_app::PullRequestEventKindV1::Opened,
        dure_app::PullRequestRefV1 {
            repository: "example/app".into(),
            number: 12,
            url: CHECK_URL.into(),
            head_branch: "topic".into(),
        },
        dure_app::PullRequestEventSubjectV1 {
            agent_id: chat.agent.clone(),
            run: OperationIdV1::new("run").unwrap(),
        },
        1,
        1,
    );
    // The first Run's opening remains after its watch expires.
    let mut first = pr.clone();
    first.subject.agent_id = AgentIdV1::new("first").unwrap();
    first.subject.run = OperationIdV1::new("earlier").unwrap();
    store.record_pull_request_events(&[first]).await.unwrap();
    store
        .record_pull_request_events(&[pr.with_source(dure_app::PullRequestSourceV1::Claim)])
        .await
        .unwrap();
    let head = "a".repeat(40);
    store
        .record_check_delivery(&chat.agent, CHECK_URL, &head, "waiting")
        .await
        .unwrap();
    store
        .queue_check_delivery(CHECK_URL, &head, "uncommitted")
        .await
        .unwrap();
    chat.restart_for_checks().await;
    chat.check_pass().await;
    assert_eq!(chat.check_status().await, "withdrawn");
    assert!(chat.check_queue().await.is_empty());
}
