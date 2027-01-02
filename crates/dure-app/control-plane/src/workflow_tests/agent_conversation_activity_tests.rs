//! The app's chat runtime tier (#732): one subscription reports what each
//! chat Agent on the backend is doing, from its committed conversation and
//! its runtime projection, without a pane open.
use super::child_limit_stop_tests::{cut_off_turn, limited_turn};
use super::child_result_delivery_tests::ChatConversation;
use super::*;
use crate::agent_conversation_activity::{
    ActivityEvent, ActivityFeed, ActivityLifecycle, AgentActivityV1, FAILURE_CAPABILITY,
    SINCE_CAPABILITY, TurnFailure, WAIT_CAPABILITY,
};
use dure_app::{
    AgentPendingRequestKindV1, AgentTimelineItemBodyV1, AgentTimelineLifecycleStateV1,
    AgentTimelineMessageRoleV1, AgentTimelineMutationV1, AgentTurnFailureCauseV1,
    AgentTurnFailureReasonV1,
};
use tokio::sync::broadcast;
use tokio::time::Duration;

struct ChatAgent {
    _root: TempDir,
    state: ServiceState,
    binding: AgentInteractionBindingV1,
    stops: Arc<AtomicUsize>,
}

async fn chat_agent() -> ChatAgent {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    let agent = AgentIdV1::new("tier-chat-agent").unwrap();
    let provider = ProviderIdV1::new("codex").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent.clone(),
            provider_id: provider.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            display_name: "Tier chat".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    let (source, binding) = initialize_structured_source_with_conversation(
        &state,
        agent,
        provider,
        Some("conversation-retained"),
    )
    .await;
    let stops = Arc::new(AtomicUsize::new(0));
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            source.provider_id,
            Arc::new(BusyStructuredRuntime {
                stop_count: Arc::clone(&stops),
                attach_count: Arc::new(AtomicUsize::new(0)),
                stop_error: None,
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    make_fixture_mutation_authority(&mut state);
    ChatAgent {
        _root: root,
        state,
        binding,
        stops,
    }
}

fn reading(
    binding: &AgentInteractionBindingV1,
    lifecycle: ActivityLifecycle,
    activity: &'static str,
    attention: &'static str,
    attention_id: Option<&str>,
    turn_completed_sequence: &str,
) -> AgentActivityV1 {
    AgentActivityV1 {
        agent_id: binding.agent_id.clone(),
        interaction_session_id: binding.interaction_session_id.clone(),
        lifecycle,
        activity,
        attention,
        attention_id: attention_id.map(str::to_owned),
        attention_since_ms: attention_id.filter(|_| attention != "error").map(|_| 10),
        compacting_since_ms: None,
        quiet_since_ms: None,
        held_until_ms: None,
        turn_failure: None,
        timeline_epoch: binding.timeline_epoch.clone(),
        turn_completed_sequence: turn_completed_sequence.into(),
        background_work: None,
        reason_code: None,
        reason_check: None,
        wait_kind: None,
        cloud_turn_unconfirmed: false,
        at_limit: false,
    }
}

async fn next_change(feed: &mut ActivityFeed, state: &ServiceState) -> AgentActivityV1 {
    match tokio::time::timeout(Duration::from_secs(5), feed.next(&state.store))
        .await
        .expect("a change is reported")
        .unwrap()
    {
        ActivityEvent::Changes {
            mut changes,
            removed,
        } => {
            assert!(removed.is_empty());
            assert_eq!(changes.len(), 1);
            changes.remove(0)
        }
        other => panic!("expected one change, got {other:?}"),
    }
}

async fn assert_quiet(feed: &mut ActivityFeed, state: &ServiceState) {
    assert!(
        tokio::time::timeout(Duration::from_millis(200), feed.next(&state.store))
            .await
            .is_err(),
        "nothing a subscriber shows changed"
    );
}

#[tokio::test]
async fn a_chat_agent_reports_each_state_once_without_a_pane_and_exits_only_when_stopped() {
    let chat = chat_agent().await;
    let state = &chat.state;
    let binding = &chat.binding;
    let (mut feed, snapshot) = ActivityFeed::open_with(
        &state.store,
        Arc::clone(&state.agent_conversation_runtimes),
        state.agent_conversations.notifications(),
        Duration::ZERO,
    )
    .await
    .unwrap();
    assert_eq!(
        snapshot,
        vec![reading(
            binding,
            ActivityLifecycle::Running,
            "waiting",
            "none",
            None,
            "0"
        )]
    );

    let mut conversation = ChatConversation {
        binding: binding.clone(),
        sequence: 0,
    };
    conversation
        .commit(
            state,
            vec![
                conversation.message("user-1", AgentTimelineMessageRoleV1::User, "Fix #12"),
                conversation.lifecycle("started-1", AgentTimelineLifecycleStateV1::TurnStarted),
            ],
        )
        .await;
    assert_eq!(
        next_change(&mut feed, state).await,
        reading(
            binding,
            ActivityLifecycle::Running,
            "working",
            "none",
            None,
            "0"
        )
    );

    // A turn that waits on a person is waiting, as a Host reports it, and
    // each request is named by its own id.
    conversation
        .commit(
            state,
            vec![conversation.ask("permission-1", AgentPendingRequestKindV1::Permission)],
        )
        .await;
    assert_eq!(
        next_change(&mut feed, state).await,
        AgentActivityV1 {
            attention_since_ms: Some(11),
            ..reading(
                binding,
                ActivityLifecycle::Running,
                "waiting",
                "approval_required",
                Some("permission-1"),
                "0"
            )
        }
    );
    conversation
        .commit(
            state,
            vec![
                conversation.answer("permission-1"),
                conversation.ask("question-2", AgentPendingRequestKindV1::Question),
            ],
        )
        .await;
    assert_eq!(
        next_change(&mut feed, state).await,
        AgentActivityV1 {
            attention_since_ms: Some(12),
            ..reading(
                binding,
                ActivityLifecycle::Running,
                "waiting",
                "input_required",
                Some("question-2"),
                "0"
            )
        }
    );

    // A finished turn moves the sequence to its TurnCompleted row.
    conversation
        .commit(
            state,
            vec![
                conversation.answer("question-2"),
                conversation.message("answer-1", AgentTimelineMessageRoleV1::Assistant, "Fixed"),
                conversation.lifecycle("completed-1", AgentTimelineLifecycleStateV1::TurnCompleted),
            ],
        )
        .await;
    let finished = next_change(&mut feed, state).await;
    let completed = state
        .store
        .latest_agent_turn_completed(&binding.interaction_session_id)
        .await
        .unwrap()
        .unwrap()
        .sequence;
    assert!(completed > 0);
    assert_eq!(
        finished,
        reading(
            binding,
            ActivityLifecycle::Running,
            "waiting",
            "none",
            None,
            &completed.to_string()
        )
    );

    // A committed row that changes nothing a subscriber shows sends nothing.
    conversation
        .commit(
            state,
            vec![conversation.row(
                "evidence-1",
                AgentTimelineItemBodyV1::ProviderEvidence {
                    namespace: "fixture".into(),
                    kind: "usage".into(),
                    value: json!({}),
                },
            )],
        )
        .await;
    assert_quiet(&mut feed, state).await;

    // A failed turn is an error named by its failure; the sequence stays at
    // the last finished turn. It is dated by that failure, and says why it
    // failed (#4550).
    let failed_at = u64::try_from(conversation.at_ms()).unwrap();
    conversation
        .commit(
            state,
            vec![
                conversation.message("user-2", AgentTimelineMessageRoleV1::User, "And #13"),
                conversation.lifecycle("started-2", AgentTimelineLifecycleStateV1::TurnStarted),
                conversation.lifecycle("failed-2", AgentTimelineLifecycleStateV1::TurnFailed),
            ],
        )
        .await;
    assert_eq!(
        next_change(&mut feed, state).await,
        AgentActivityV1 {
            attention_since_ms: Some(failed_at),
            turn_failure: Some(TurnFailure {
                reason: AgentTurnFailureReasonV1::ProviderError,
                cause: None,
            }),
            ..reading(
                binding,
                ActivityLifecycle::Running,
                "waiting",
                "error",
                Some("failed-2"),
                &completed.to_string()
            )
        }
    );

    // Stopping the runtime announces itself: the Agent exits once stopped.
    agent_runtime_close_apply::apply(
        state,
        "tier-stop",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id: binding.agent_id.clone(),
        },
    )
    .await
    .unwrap();
    assert_eq!(chat.stops.load(Ordering::SeqCst), 1);
    assert_eq!(
        next_change(&mut feed, state).await,
        reading(
            binding,
            ActivityLifecycle::Exited,
            "waiting",
            "none",
            None,
            &completed.to_string()
        )
    );

    // A new subscriber reads the same state in its snapshot.
    let (_, snapshot) = ActivityFeed::open(state).await.unwrap();
    assert_eq!(snapshot[0].lifecycle, ActivityLifecycle::Exited);
}

#[tokio::test]
async fn dropped_announcements_are_answered_with_a_fresh_snapshot() {
    let chat = chat_agent().await;
    let state = &chat.state;
    let (sender, receiver) = broadcast::channel(1);
    let (mut feed, _) = ActivityFeed::open_with(
        &state.store,
        Arc::clone(&state.agent_conversation_runtimes),
        receiver,
        Duration::ZERO,
    )
    .await
    .unwrap();
    let mut conversation = ChatConversation {
        binding: chat.binding.clone(),
        sequence: 0,
    };
    // The change is committed, but its announcement is among those dropped.
    conversation
        .write_unannounced(
            state,
            vec![conversation.ask("permission-1", AgentPendingRequestKindV1::Permission)],
        )
        .await;
    for sequence in 1..=3 {
        sender
            .send(crate::agent_conversation::AgentConversationNotificationV1 {
                interaction_session_id: chat.binding.interaction_session_id.clone(),
                timeline_cursor: dure_app::AgentTimelineCursorV1 {
                    epoch: chat.binding.timeline_epoch.clone(),
                    sequence,
                },
                kinds: vec![
                    crate::agent_conversation::AgentConversationNotificationKindV1::Timeline,
                ],
            })
            .unwrap();
    }
    assert_eq!(
        feed.next(&state.store).await.unwrap(),
        ActivityEvent::Snapshot(vec![reading(
            &chat.binding,
            ActivityLifecycle::Running,
            "waiting",
            "approval_required",
            Some("permission-1"),
            "0"
        )])
    );
}

/// The Hmux Session generation `binding`'s Chat runtime relays in.
pub(super) fn relay_of(binding: &AgentInteractionBindingV1) -> WorkflowSessionGenerationV1 {
    WorkflowSessionGenerationV1 {
        session_id: "chat-relay".into(),
        workspace_id: "workspace-relay".into(),
        provider_id: binding.provider_id.clone(),
        runner_principal: "principal-relay".into(),
        runner_instance: "runner-relay".into(),
        channel_epoch: "1".into(),
        host_instance_id: "host-relay".into(),
        terminal_epoch: "terminal-relay".into(),
    }
}

/// A `sessions.list` / `sessions.show` row of `session` as Hmux observed it.
pub(super) fn session_row(session: &WorkflowSessionGenerationV1, health: &str) -> Value {
    json!({
        "session_id": session.session_id,
        "workspace_id": session.workspace_id,
        "provider_id": session.provider_id,
        "runner_principal": session.runner_principal,
        "runner_instance": session.runner_instance,
        "channel_epoch": session.channel_epoch,
        "host_instance_id": session.host_instance_id,
        "terminal_epoch": session.terminal_epoch,
        "health": health,
    })
}

/// The `chatRuntime` a row of `binding`'s relay carries while its
/// conversation reads `activity`, naming the Agent as [`chat_agent`] records
/// it.
fn chat_runtime_row(binding: &AgentInteractionBindingV1, activity: &str) -> Value {
    json!({
        "agentId": binding.agent_id,
        "name": "Tier chat",
        "interactionSessionId": binding.interaction_session_id,
        "lifecycle": "running",
        "activity": activity,
        "attention": "none",
        "timelineEpoch": binding.timeline_epoch,
        "turnCompletedSequence": "0",
        "executionProfile": binding.execution_profile,
    })
}

/// Registers `runtime` as the one Chat runtime of its binding's provider.
pub(super) fn host_chat_runtime(state: &mut ServiceState, runtime: HostingChatRuntime) {
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(runtime.binding.provider_id.clone(), Arc::new(runtime))
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
}

/// A Chat runtime's provider runs in an Hmux Session whose Host is never told
/// a turn started, so `sessions.list` and `sessions.show` add to that exact
/// live generation the runtime's Agent, its account and what its
/// conversation says it is doing (#1791), as the app reads it. The Agent
/// comes with the name this backend records for it, so a listing names a
/// Chat Run no app lists as `dure ls` names a terminal Run (#2003).
#[tokio::test]
async fn a_session_a_chat_runtime_runs_in_names_its_agent_and_state() {
    let (_root, state, binding, relay) = hosted_chat().await;
    let mut successor = relay.clone();
    successor.terminal_epoch = "terminal-successor".into();
    let mut rows = vec![
        session_row(&relay, "healthy"),
        session_row(&successor, "healthy"),
        session_row(&relay, "exited"),
    ];
    crate::session_chat_runtime::attach(&state, &mut rows).await;
    assert_eq!(
        rows[0]["chatRuntime"],
        chat_runtime_row(&binding, "waiting")
    );
    assert!(
        rows[1].get("chatRuntime").is_none(),
        "a live runtime answers for its exact generation only"
    );
    assert!(
        rows[2].get("chatRuntime").is_none(),
        "a Session that is not live runs nothing"
    );

    // A turn in progress is working, though its Host never heard of it.
    let mut conversation = ChatConversation {
        binding: binding.clone(),
        sequence: 0,
    };
    conversation
        .commit(
            &state,
            vec![
                conversation.message("user-1", AgentTimelineMessageRoleV1::User, "Fix #12"),
                conversation.lifecycle("started-1", AgentTimelineLifecycleStateV1::TurnStarted),
            ],
        )
        .await;
    let mut rows = vec![session_row(&relay, "healthy")];
    crate::session_chat_runtime::attach(&state, &mut rows).await;
    assert_eq!(
        rows[0]["chatRuntime"],
        chat_runtime_row(&binding, "working")
    );
    // A slow reconnect can finish its first sync before the connection
    // is registered. No new timeline event follows for a silent turn.
    let (mut feed, snapshot) = ActivityFeed::open(&state).await.unwrap();
    assert_eq!(snapshot[0].quiet_since_ms, None);
    let commands = Arc::new(super::child_result_delivery_tests::RecordingCommands::default());
    *commands.quiet_since.lock().unwrap() = Some(123);
    state
        .agent_conversation_runtimes
        .register_attached(state.agent_conversations.service(), &binding, commands)
        .await
        .unwrap();
    assert_eq!(
        next_change(&mut feed, &state).await.quiet_since_ms,
        Some(123)
    );
    let mut quiet = chat_runtime_row(&binding, "working");
    quiet["quietSinceMs"] = json!(123);
    assert_eq!(listed_chat_runtime(&state, &relay).await, quiet);
    state
        .agent_conversation_runtimes
        .register(binding, Arc::new(UnansweredCommands))
        .unwrap();
    assert!(
        listed_chat_runtime(&state, &relay)
            .await
            .get("quietSinceMs")
            .is_none()
    );
}

/// The `chatRuntime` `attach` adds to the live row of `relay`.
async fn listed_chat_runtime(state: &ServiceState, relay: &WorkflowSessionGenerationV1) -> Value {
    let mut rows = vec![session_row(relay, "healthy")];
    crate::session_chat_runtime::attach(state, &mut rows).await;
    rows[0]["chatRuntime"].take()
}

async fn hosted_chat() -> (
    TempDir,
    ServiceState,
    AgentInteractionBindingV1,
    WorkflowSessionGenerationV1,
) {
    let ChatAgent {
        _root,
        mut state,
        binding,
        ..
    } = chat_agent().await;
    let relay = relay_of(&binding);
    host_chat_runtime(
        &mut state,
        HostingChatRuntime {
            session: relay.clone(),
            binding: binding.clone(),
            recorded_relay: None,
            activity: ProviderActivity::Unreported,
        },
    );
    (_root, state, binding, relay)
}

#[tokio::test]
async fn a_chat_row_marks_a_turn_finished_while_the_same_input_waits() {
    use dure_app::AgentTimelineLifecycleStateV1::{TurnCompleted, TurnStarted};
    use dure_app::{AgentCancelQueuedTurnV1, AgentQueuedTurnStore as _, AgentStartTurnIntentV1};

    let (_root, state, binding, relay) = hosted_chat().await;
    let register = || {
        state
            .agent_conversation_runtimes
            .register(binding.clone(), Arc::new(UnansweredCommands))
            .unwrap()
    };
    register();
    let mut chat = ChatConversation {
        binding: binding.clone(),
        sequence: 0,
    };
    chat.commit(&state, vec![chat.lifecycle("started", TurnStarted)])
        .await;
    let since = crate::now_ms().unwrap() - 20 * 60_000;
    let enqueue = async |id: &str| {
        let intent = AgentStartTurnIntentV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id.clone(),
            runtime: binding.runtime.clone(),
            turn_id: dure_app::AgentTurnIdV1::new(format!("turn-{id}")).unwrap(),
            client_message_id: dure_app::AgentClientMessageIdV1::new(id).unwrap(),
            input: "private input".into(),
            requested_at_ms: since,
        };
        state.store.enqueue_agent_turn(&intent, None).await.unwrap();
        intent.client_message_id
    };
    let first = enqueue("first").await;
    enqueue("second").await;
    let wait = async || listed_chat_runtime(&state, &relay).await["queuedInputs"].take();
    let ordinary = json!({"count": 2, "sinceMs": since});
    let marked = json!({"count": 2, "sinceMs": since, "turnCompletedWhileWaiting": true});
    // A long working turn and repeated reads alone say nothing.
    assert_eq!(wait().await, ordinary);
    assert_eq!(wait().await, ordinary);
    chat.commit(&state, vec![chat.lifecycle("finished", TurnCompleted)])
        .await;
    assert_eq!(wait().await, marked);
    assert_eq!(wait().await, marked);

    // The next head was already waiting, with the same timestamp and count.
    state
        .store
        .cancel_queued_agent_turn(
            &AgentCancelQueuedTurnV1 {
                schema_version: 1,
                interaction_session_id: binding.interaction_session_id.clone(),
                client_message_id: first,
                notice_revision: None,
            },
            since + 1,
        )
        .await
        .unwrap();
    enqueue("third").await;
    assert_eq!(wait().await, ordinary);
    chat.commit(&state, vec![chat.lifecycle("next", TurnCompleted)])
        .await;
    assert_eq!(wait().await, marked);
    // Recovery reattaches even when the binding is unchanged.
    register();
    assert_eq!(wait().await, ordinary);
    chat.commit(&state, vec![chat.lifecycle("again", TurnCompleted)])
        .await;
    assert_eq!(wait().await, marked);
    // A disconnected provider may still have a listed conversation.
    state
        .agent_conversation_runtimes
        .retire(&binding.interaction_session_id, &binding.runtime)
        .unwrap();
    assert_eq!(wait().await, ordinary);
}

/// A Chat row whose turn ended reads background work its provider reports
/// still running as a terminal row's Host reads it: working, with
/// backgroundWork beside it, so `dure ls` shows waiting+background. A
/// provider that says none leaves it plain waiting; one that can't say, one
/// that doesn't report the fact and one that doesn't answer in time leave the
/// field out, and the listing never waits on a provider past its deadline.
/// During a turn no provider is asked (#2723).
#[tokio::test]
async fn a_chat_row_carries_the_background_work_its_provider_reports() {
    let ChatAgent {
        _root,
        mut state,
        binding,
        ..
    } = chat_agent().await;
    let relay = relay_of(&binding);
    let answering = |activity| HostingChatRuntime {
        session: relay.clone(),
        binding: binding.clone(),
        recorded_relay: None,
        activity,
    };
    let reports = ProviderActivity::background_work;
    // Claude began a turn by itself, which the conversation has not
    // recorded yet (#2836).
    let own_turn = ProviderActivity::Reports(Some(
        crate::hmux_session_inspection::AgentActivityEvidence {
            background_work: Some(false),
            working: true,
            ..Default::default()
        },
    ));
    for (provider, activity, shown) in [
        (reports(Some(true)), "working", Some(true)),
        (own_turn, "working", None),
        (reports(Some(false)), "waiting", Some(false)),
        (reports(None), "waiting", None),
        (ProviderActivity::Reports(None), "waiting", None),
        (ProviderActivity::Unreported, "waiting", None),
        (ProviderActivity::Hangs, "waiting", None),
    ] {
        host_chat_runtime(&mut state, answering(provider));
        let mut expected = chat_runtime_row(&binding, activity);
        if let Some(shown) = shown {
            expected["backgroundWork"] = json!(shown);
        }
        let listed =
            tokio::time::timeout(Duration::from_secs(5), listed_chat_runtime(&state, &relay))
                .await
                .expect("a listing doesn't wait on a provider past its deadline");
        assert_eq!(listed, expected);
    }

    host_chat_runtime(&mut state, answering(reports(Some(true))));
    let mut conversation = ChatConversation {
        binding: binding.clone(),
        sequence: 0,
    };
    conversation
        .commit(
            &state,
            vec![
                conversation.message("user-1", AgentTimelineMessageRoleV1::User, "Fix #12"),
                conversation.lifecycle("started-1", AgentTimelineLifecycleStateV1::TurnStarted),
            ],
        )
        .await;
    assert_eq!(
        listed_chat_runtime(&state, &relay).await,
        chat_runtime_row(&binding, "working")
    );
}

/// A row whose conversation waits on a failed turn says why it failed, as a
/// terminal row's Host does, and when the limit it stopped at resets (#2672).
/// The next turn clears both.
#[tokio::test]
async fn a_chat_row_stopped_at_its_providers_limit_says_so_and_when_it_resets() {
    let ChatAgent {
        _root,
        mut state,
        binding,
        ..
    } = chat_agent().await;
    let relay = relay_of(&binding);
    host_chat_runtime(
        &mut state,
        HostingChatRuntime {
            session: relay.clone(),
            binding: binding.clone(),
            recorded_relay: None,
            activity: ProviderActivity::Unreported,
        },
    );
    let mut conversation = ChatConversation {
        binding,
        sequence: 0,
    };
    let resets_at_ms = conversation.at_ms() + 60 * 60 * 1_000;
    // The fixture's turns share one message ID, by which a turn's reset is
    // found, so the turn that names one comes last.
    for (id, reason, reset, shown_reset) in [
        ("1", "provider_error", None, Value::Null),
        ("2", "usage_limit", None, Value::Null),
        ("3", "rate_limit", Some(resets_at_ms), json!(resets_at_ms)),
    ] {
        let rows = limited_turn(&conversation, id, reason, reset);
        conversation.commit(&state, rows).await;
        let mut rows = vec![session_row(&relay, "healthy")];
        crate::session_chat_runtime::attach(&state, &mut rows).await;
        let chat = &rows[0]["chatRuntime"];
        assert_eq!(chat["attention"], "error", "{chat}");
        assert_eq!(chat["turnFailure"], reason, "{chat}");
        assert_eq!(chat["limitResetsAtMs"], shown_reset, "{chat}");
    }
    conversation
        .commit(
            &state,
            vec![
                conversation.message("user-4", AgentTimelineMessageRoleV1::User, "Go on"),
                conversation.lifecycle("started-4", AgentTimelineLifecycleStateV1::TurnStarted),
            ],
        )
        .await;
    let mut rows = vec![session_row(&relay, "healthy")];
    crate::session_chat_runtime::attach(&state, &mut rows).await;
    assert!(rows[0]["chatRuntime"].get("turnFailure").is_none());
}

/// Right after a backend starts, its recovery has not attached a Chat
/// runtime yet, though the runtime's provider still runs in its relay. The
/// row of that Session names the Agent from the runtime's launch record, so a
/// sender reaches the conversation and never writes into the relay's
/// terminal (#1893). A Session the record does not name stays unnamed.
#[tokio::test]
async fn a_relay_whose_chat_runtime_is_not_attached_yet_names_its_agent() {
    let ChatAgent {
        _root,
        mut state,
        binding,
        ..
    } = chat_agent().await;
    let relay = relay_of(&binding);
    let mut attached_elsewhere = relay.clone();
    attached_elsewhere.session_id = "chat-relay-never-listed".into();
    host_chat_runtime(
        &mut state,
        HostingChatRuntime {
            session: attached_elsewhere,
            binding: binding.clone(),
            recorded_relay: Some(relay.session_id.clone()),
            activity: ProviderActivity::Unreported,
        },
    );
    let mut unrecorded = relay.clone();
    unrecorded.session_id = "chat-other".into();
    let mut rows = vec![
        session_row(&relay, "healthy"),
        session_row(&unrecorded, "healthy"),
        session_row(&relay, "exited"),
    ];
    crate::session_chat_runtime::attach(&state, &mut rows).await;
    assert_eq!(
        rows[0]["chatRuntime"],
        chat_runtime_row(&binding, "waiting")
    );
    assert!(rows[1].get("chatRuntime").is_none());
    assert!(
        rows[2].get("chatRuntime").is_none(),
        "a Session that is not live runs nothing"
    );
    assert_eq!(
        state
            .structured_runtimes
            .hosted_binding(&state.store, &relay)
            .await,
        Some(binding),
        "orchestration names the same Chat runtime"
    );
}

#[tokio::test]
async fn a_chat_agent_whose_runtime_is_changing_is_starting() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (agent_id, _) = admit_structured_to_native_transition(&state).await;
    let (_, snapshot) = ActivityFeed::open(&state).await.unwrap();
    assert_eq!(snapshot.len(), 1);
    assert_eq!(snapshot[0].agent_id, agent_id);
    assert_eq!(snapshot[0].lifecycle, ActivityLifecycle::Starting);
}

fn announces(
    binding: &AgentInteractionBindingV1,
    kind: crate::agent_conversation::AgentConversationNotificationKindV1,
) -> crate::agent_conversation::AgentConversationNotificationV1 {
    crate::agent_conversation::AgentConversationNotificationV1 {
        interaction_session_id: binding.interaction_session_id.clone(),
        timeline_cursor: dure_app::AgentTimelineCursorV1 {
            epoch: binding.timeline_epoch.clone(),
            sequence: 1,
        },
        kinds: vec![kind],
    }
}

/// A conversation that could not be read as it changed may wait on a person
/// and change no more. It is read again soon, whether nothing else happens
/// or another one streams.
#[tokio::test]
async fn a_conversation_that_could_not_be_read_is_read_again() {
    for streaming in [false, true] {
        let chat = chat_agent().await;
        let state = &chat.state;
        let (sender, receiver) = broadcast::channel(1024);
        let (mut feed, _) = ActivityFeed::open_with(
            &state.store,
            Arc::clone(&state.agent_conversation_runtimes),
            receiver,
            Duration::ZERO,
        )
        .await
        .unwrap();
        let mut conversation = ChatConversation {
            binding: chat.binding.clone(),
            sequence: 0,
        };
        let ask = conversation.ask("permission-1", AgentPendingRequestKindV1::Permission);
        conversation.write_unannounced(state, vec![ask]).await;
        feed.fail_to_read(&chat.binding.interaction_session_id);
        let text = announces(
            &chat.binding,
            crate::agent_conversation::AgentConversationNotificationKindV1::LiveText,
        );
        let others = tokio::spawn(async move {
            loop {
                if streaming && sender.send(text.clone()).is_err() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        });
        let change = tokio::time::timeout(Duration::from_secs(60), feed.next(&state.store))
            .await
            .expect("it is read again")
            .unwrap();
        others.abort();
        let waits = reading(
            &chat.binding,
            ActivityLifecycle::Running,
            "waiting",
            "approval_required",
            Some("permission-1"),
            "0",
        );
        assert_eq!(
            change,
            ActivityEvent::Changes {
                changes: vec![waits],
                removed: Vec::new(),
            },
            "streaming: {streaming}"
        );
    }
}

/// Streamed text is taken as it comes, also while changes are gathered: left
/// in the channel it would fill it, and cost a fresh snapshot.
#[tokio::test]
async fn streamed_text_is_taken_as_it_comes() {
    let chat = chat_agent().await;
    let (sender, receiver) = broadcast::channel(4);
    let store = Arc::clone(&chat.state.store);
    let runtimes = Arc::clone(&chat.state.agent_conversation_runtimes);
    let (mut feed, _) = ActivityFeed::open_with(&store, runtimes, receiver, Duration::from_secs(1))
        .await
        .unwrap();
    // Time stands still while the test yields, so a window would stay open.
    tokio::time::pause();
    let reads = tokio::spawn(async move { feed.next(&store).await });
    for _ in 0..16 {
        let text = announces(
            &chat.binding,
            crate::agent_conversation::AgentConversationNotificationKindV1::LiveText,
        );
        sender.send(text).unwrap();
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
        assert_eq!(sender.len(), 0);
    }
    assert!(!reads.is_finished());
    reads.abort();
}

/// A Chat agent whose runtime change parked in `repair_required` is stopped,
/// not still connecting: the activity tier reports `exited` and `observe_agent`
/// reports `stopped`, while `chat_runtime` keeps it distinct from a stopped
/// agent so the phone still lists it (#2439).
#[tokio::test]
async fn a_parked_repair_required_chat_agent_reads_as_exited_not_connecting() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let (agent_id, _, operation_id) = admit_structured_credential_transition(&state).await;
    let admitted = state
        .store
        .agent_runtime_transition(&operation_id)
        .await
        .unwrap()
        .unwrap();

    // While the transition is still moving, it reads as Starting ("Connecting").
    let active = crate::agent_conversation_activity::observe(
        &state.store,
        &state.agent_conversation_runtimes,
        &agent_id,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(active.lifecycle, ActivityLifecycle::Starting);
    assert!(matches!(
        crate::agent_conversation_outcome::chat_runtime(&state.store, &agent_id)
            .await
            .unwrap(),
        Some(crate::agent_conversation_outcome::ChatRuntime::Changing(_))
    ));
    assert_eq!(
        crate::agent_conversation_outcome::observe_agent(&state, &agent_id).await,
        None
    );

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
    state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id,
            expected_journal_revision: stopped.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::RepairRequired {
                replacement_workspace: None,
                failure: AgentRuntimeTargetFailureV1::new(
                    AgentRuntimeTargetFailureKindV1::CredentialUnavailable,
                    "codex_app_server_credential_unavailable",
                )
                .unwrap(),
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::PreserveExisting,
            },
            advanced_at_ms: 40,
        })
        .await
        .unwrap();

    // Once parked for repair, nothing is connecting: lifecycle is Exited,
    // observe_agent reports stopped, and chat_runtime reports RepairRequired.
    let parked = crate::agent_conversation_activity::observe(
        &state.store,
        &state.agent_conversation_runtimes,
        &agent_id,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(parked.lifecycle, ActivityLifecycle::Exited);
    assert!(matches!(
        crate::agent_conversation_outcome::chat_runtime(&state.store, &agent_id)
            .await
            .unwrap(),
        Some(crate::agent_conversation_outcome::ChatRuntime::RepairRequired(_))
    ));
    assert_eq!(
        crate::agent_conversation_outcome::observe_agent(&state, &agent_id).await,
        Some(json!({ "state": "stopped" }))
    );
}

/// A hibernated (dormant) Chat agent is stopped until input wakes it, never
/// still connecting: `chat_runtime` reports `Dormant`, the activity tier
/// reports `exited` and `observe_agent` reports `stopped`.
#[tokio::test]
async fn a_dormant_hibernated_chat_agent_reads_as_exited_not_connecting() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let (conversation, _provider) =
        super::child_result_delivery_tests::chat_coordinator(&state).await;
    let agent_id = conversation.binding.agent_id.clone();
    let selection = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let operation_id = OperationIdV1::new("dormant-hibernate-1").unwrap();
    let intent = AgentRuntimeTransitionIntentV1 {
        schema_version: 1,
        operation_id: operation_id.clone(),
        idempotency_key: "dormant-hibernate-key-1".into(),
        source: selection.clone(),
        source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol {
            binding: conversation.binding.clone(),
        },
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::from_option(
            conversation.binding.provider_conversation_ref.clone(),
        )
        .unwrap(),
        target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
        target_execution_profile: selection.execution_profile,
        target_launch_selection: None,
        workspace_move: None,
        requested_at_ms: conversation.binding.updated_at_ms + 1,
        pending_scheduled_prompts: None,
        continues_turn_stopped_by: None,
        target_provider_id: None,
    };
    let admitted = state
        .store
        .admit_deferred_agent_runtime_transition(&intent)
        .await
        .unwrap();
    let dormant = state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id,
            expected_journal_revision: admitted.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: conversation.binding.updated_at_ms + 2,
        })
        .await
        .unwrap();
    assert!(dormant.is_dormant());

    use crate::agent_conversation_outcome::resting_chats;
    let mut page = [conversation.binding.clone()];
    assert!(
        resting_chats(&state.store, &page)
            .await
            .contains_key(&agent_id)
    );
    page[0].binding_revision += 1;
    assert!(resting_chats(&state.store, &page).await.is_empty());

    let observed = crate::agent_conversation_activity::observe(
        &state.store,
        &state.agent_conversation_runtimes,
        &agent_id,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(observed.lifecycle, ActivityLifecycle::Exited);
    let (_, snapshot) = ActivityFeed::open(&state).await.unwrap();
    assert_eq!(
        snapshot.iter().find(|row| row.agent_id == agent_id),
        Some(&observed)
    );
    assert!(matches!(
        crate::agent_conversation_outcome::chat_runtime(&state.store, &agent_id)
            .await
            .unwrap(),
        Some(crate::agent_conversation_outcome::ChatRuntime::Dormant { .. })
    ));
    assert_eq!(
        crate::agent_conversation_outcome::observe_agent(&state, &agent_id).await,
        Some(json!({ "state": "stopped" }))
    );

    // It rests from the Session its launch record names (#3928).
    let relay = relay_of(&conversation.binding);
    host_chat_runtime(
        &mut state,
        HostingChatRuntime {
            session: relay.clone(),
            binding: conversation.binding.clone(),
            recorded_relay: Some(relay.session_id.clone()),
            activity: ProviderActivity::Unreported,
        },
    );
    let body = json!({"schemaVersion": 1});
    let resting = crate::agent_runtime_resting::list(&state, &body).await;
    assert_eq!(
        resting.unwrap()["agents"][0]["session"],
        json!({ "sessionId": relay.session_id })
    );
}

/// A Chat whose runtime recovery could not reattach on its own login, with a
/// prompt queued for it, read as working everywhere: nothing would take the
/// prompt until someone signs in again (#2662). Every reader now reads it as
/// waiting on an error, which every app, the CLI and the phone already show.
/// The app's feed carries no field it doesn't know, while a Session listing
/// names the runtime's code beside it. The reading lasts for that exact
/// binding: a changed binding reads as its timeline says, and so does the
/// conversation once a runtime registers, its prompt still queued.
#[tokio::test]
async fn a_prompt_behind_a_login_recovery_could_not_reattach_on_waits_on_that_error() {
    let ChatAgent {
        _root,
        mut state,
        binding,
        ..
    } = chat_agent().await;
    let relay = relay_of(&binding);
    host_chat_runtime(
        &mut state,
        HostingChatRuntime {
            session: relay.clone(),
            binding: binding.clone(),
            recorded_relay: None,
            activity: ProviderActivity::Unreported,
        },
    );
    state
        .agent_conversations
        .deliver_input(
            &dure_app::AgentStartTurnIntentV1 {
                schema_version: 1,
                interaction_session_id: binding.interaction_session_id.clone(),
                runtime: binding.runtime.clone(),
                turn_id: dure_app::AgentTurnIdV1::new("turn-queued").unwrap(),
                client_message_id: dure_app::AgentClientMessageIdV1::new("message-queued").unwrap(),
                input: "continue the work".into(),
                requested_at_ms: binding.updated_at_ms + 1,
            },
            None,
        )
        .await
        .unwrap();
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
    let queued_on = async |binding: &AgentInteractionBindingV1| {
        crate::agent_conversation_outcome::read_tail(&state.store, binding, 1)
            .await
            .unwrap()
            .unwrap()
            .queued_inputs
            .inputs
            .len()
    };
    // What it read before: a prompt that waits is work. The row says how many
    // wait, and since when (#4189).
    assert_eq!(read().await.activity, "working");
    let queued_inputs = json!({ "count": 1, "sinceMs": binding.updated_at_ms + 1 });
    let mut listed = chat_runtime_row(&binding, "working");
    listed["queuedInputs"] = queued_inputs.clone();
    assert_eq!(listed_chat_runtime(&state, &relay).await, listed);

    assert!(state.agent_conversation_runtimes.keep_login_failure(
        &binding,
        "codex_app_server_credential_stale",
        None
    ));
    let login = "login:codex_app_server_credential_stale:message-queued".to_owned();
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
            Some(login.as_str()),
            Some("codex_app_server_credential_stale")
        )
    );
    let fed = serde_json::to_value(&waiting).unwrap();
    assert_eq!(fed["activity"], "waiting");
    assert_eq!(fed["attention"], "error");
    assert!(fed.get("reasonCode").is_none(), "{fed}");
    let mut listed = chat_runtime_row(&binding, "waiting");
    listed["attention"] = json!("error");
    listed["attentionId"] = json!(login);
    listed["reasonCode"] = json!("codex_app_server_credential_stale");
    listed["queuedInputs"] = queued_inputs.clone();
    assert_eq!(listed_chat_runtime(&state, &relay).await, listed);
    assert_eq!(queued_on(&binding).await, 1);

    // A binding that changed is another runtime: its conversation reads as
    // its timeline says.
    let moved = state
        .store
        .replace_agent_interaction_runtime(&AgentRuntimeReplacementV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: binding.interaction_session_id.clone(),
            expected_binding_revision: binding.binding_revision,
            source: binding.runtime.clone(),
            source_execution_profile: binding.execution_profile.clone(),
            target: AgentProviderRuntimeFenceV1 {
                runtime_generation: "runtime-moved".into(),
                provider_epoch: "provider-moved".into(),
            },
            target_execution_profile: binding.execution_profile.clone(),
            provider_conversation_ref: binding.provider_conversation_ref.clone(),
            replaced_at_ms: binding.updated_at_ms + 2,
            target_provider_id: None,
        })
        .await
        .unwrap();
    let after_move = read().await;
    assert_eq!(
        (
            after_move.attention,
            after_move.attention_id,
            after_move.reason_code
        ),
        ("none", None, None)
    );
    // Reading the newer binding dropped the failure of the one it replaced.
    assert_eq!(
        state.agent_conversation_runtimes.reattach_failure(&binding),
        None
    );

    // Signed in again, the next attach registers a runtime: the prompt that
    // waited is work again, still queued for it.
    assert!(state.agent_conversation_runtimes.keep_login_failure(
        &moved,
        "codex_app_server_credential_unavailable",
        None
    ));
    // Failed another way, it is a new wait, which a person is told of.
    assert_eq!(
        read().await.attention_id.as_deref(),
        Some("login:codex_app_server_credential_unavailable:message-queued")
    );
    // A login refused by a check of its account's folder is listed with that
    // check beside the code, which the clients word; the feed names neither
    // (#2662).
    assert!(state.agent_conversation_runtimes.keep_login_failure(
        &moved,
        "managed_provider_credential_unavailable",
        Some("provider_account_login_untrusted"),
    ));
    let checked = read().await;
    assert_eq!(
        checked.reason_check,
        Some("provider_account_login_untrusted")
    );
    let fed = serde_json::to_value(&checked).unwrap();
    assert!(fed.get("reasonCheck").is_none(), "{fed}");
    let row = listed_chat_runtime(&state, &relay).await;
    assert_eq!(
        (&row["reasonCode"], &row["reasonCheck"]),
        (
            &json!("managed_provider_credential_unavailable"),
            &json!("provider_account_login_untrusted")
        ),
        "{row}"
    );
    // A park is listed waiting on its error too, and its code, which isn't
    // a login's, is no `reasonCode`: the clients would word it as one.
    assert!(state.agent_conversation_runtimes.keep_park(
        &moved,
        "managed_provider_stop_failed",
        crate::runtime_login_failures::WaitsFor::Resume,
    ));
    let mut listed = chat_runtime_row(&moved, "waiting");
    listed["queuedInputs"] = queued_inputs;
    listed["attention"] = json!("error");
    listed["attentionId"] = json!("resume:managed_provider_stop_failed:message-queued");
    assert_eq!(listed_chat_runtime(&state, &relay).await, listed);
    state
        .agent_conversation_runtimes
        .register(moved.clone(), Arc::new(UnansweredCommands))
        .unwrap();
    let working = read().await;
    assert_eq!(
        (working.activity, working.attention, working.reason_code),
        ("working", "none", None)
    );
    assert_eq!(
        listed_chat_runtime(&state, &relay).await["attention"],
        "none"
    );
    assert_eq!(queued_on(&moved).await, 1);
    // Its readers are told, though nothing else they read changed.
    assert_eq!(
        state.agent_conversation_runtimes.take_cleared_waits(),
        std::slice::from_ref(&binding.agent_id)
    );
}

/// A provider that is never asked anything here.
struct UnansweredCommands;

impl crate::agent_conversation::AgentProviderCommands for UnansweredCommands {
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

/// The next change the feed sends of `agent`.
async fn next_record(
    client: &mut tokio::io::BufReader<dure_backend_client::local_stream::LocalStream>,
    agent: &AgentIdV1,
) -> Value {
    use tokio::io::AsyncBufReadExt;
    let mut event = String::new();
    tokio::time::timeout(Duration::from_secs(10), client.read_line(&mut event))
        .await
        .expect("it hears of the change")
        .unwrap();
    let event: Value = serde_json::from_str(&event).unwrap();
    event["event"]["changes"]
        .as_array()
        .and_then(|changes| {
            changes
                .iter()
                .find(|record| record["agentId"] == agent.as_str())
        })
        .cloned()
        .unwrap_or_else(|| panic!("{event}"))
}

/// Opens the activity feed over the backend's socket, as the app's transport
/// does, asking for `form` too, if any; with the record it opened with for
/// `agent`.
async fn subscribe_activity(
    state: &Arc<ServiceState>,
    agent: &AgentIdV1,
    form: Option<&str>,
) -> (
    tokio::io::BufReader<dure_backend_client::local_stream::LocalStream>,
    tokio::task::JoinHandle<std::io::Result<()>>,
    Value,
) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let mut required = vec![
        "agent_conversation.activity.v1",
        "backend.connection.persistent",
    ];
    required.extend(form);
    let request = json!({
        "schemaVersion": 1,
        "apiVersion": BACKEND_PROTOCOL_API,
        "kind": BACKEND_REQUEST_KIND,
        "requestId": "activity",
        "operation": crate::agent_conversation_activity::SUBSCRIBE_OPERATION,
        "expected": {
            "backendId": state.descriptor.backend_id,
            "generation": state.descriptor.generation,
            "protocol": {
                "minimum": { "major": 1, "minor": 0 },
                "maximum": { "major": 1, "minor": 0 }
            },
            "requiredCapabilities": required
        },
        "body": { "schemaVersion": 1 },
        "connection": { "mode": "persistent_v1" }
    });
    let (client, server) = crate::fixture_stream::pair().await;
    let served = tokio::spawn(handle_connection(Arc::clone(state), server.into()));
    let mut client = tokio::io::BufReader::new(client);
    client
        .get_mut()
        .write_all(format!("{request}\n").as_bytes())
        .await
        .unwrap();
    let mut accepted = String::new();
    client.read_line(&mut accepted).await.unwrap();
    let accepted: Value = serde_json::from_str(&accepted).unwrap();
    let opened = accepted["result"]["agents"]
        .as_array()
        .unwrap_or_else(|| panic!("{accepted}"))
        .iter()
        .find(|record| record["agentId"] == agent.as_str())
        .cloned()
        .unwrap_or_else(|| panic!("{accepted}"));
    (client, served, opened)
}

/// The since form, the whole way over the backend's socket: a subscriber
/// that asks for it is told when an open request began, as its provider left
/// it undated. One that asks for the wait form alone is not (#4149).
#[tokio::test]
async fn a_subscriber_that_asks_for_the_since_form_hears_when_a_request_began() {
    let chat = chat_agent().await;
    let mut conversation = ChatConversation {
        binding: chat.binding.clone(),
        sequence: 0,
    };
    let mut asks = conversation.ask("permission-1", AgentPendingRequestKindV1::Permission);
    if let AgentTimelineMutationV1::PutPending { request } = &mut asks {
        request.created_at_ms = 0;
    }
    conversation.commit(&chat.state, vec![asks]).await;
    let recorded = conversation.at_ms();
    let state = Arc::new(chat.state);
    let agent = &chat.binding.agent_id;
    for (form, since) in [
        (SINCE_CAPABILITY, json!(recorded)),
        (WAIT_CAPABILITY, Value::Null),
    ] {
        let (client, served, opened) = subscribe_activity(&state, agent, Some(form)).await;
        assert_eq!(opened["attentionId"], "permission-1", "{opened}");
        assert_eq!(opened["attentionSinceUnixMs"], since, "{opened}");
        drop(client);
        served.await.unwrap().unwrap();
    }
}

/// A failed turn is dated the same way (#4550), and only in the since form.
#[tokio::test]
async fn a_subscriber_that_asks_for_the_since_form_hears_when_a_turn_failed() {
    let chat = chat_agent().await;
    let mut conversation = ChatConversation {
        binding: chat.binding.clone(),
        sequence: 0,
    };
    let failed_at = conversation.at_ms();
    conversation
        .commit(
            &chat.state,
            vec![
                conversation.message("user-1", AgentTimelineMessageRoleV1::User, "Fix #12"),
                conversation.lifecycle("started-1", AgentTimelineLifecycleStateV1::TurnStarted),
                conversation.lifecycle("failed-1", AgentTimelineLifecycleStateV1::TurnFailed),
            ],
        )
        .await;
    let state = Arc::new(chat.state);
    let agent = &chat.binding.agent_id;
    for (form, since) in [
        (SINCE_CAPABILITY, json!(failed_at)),
        (WAIT_CAPABILITY, Value::Null),
    ] {
        let (client, served, opened) = subscribe_activity(&state, agent, Some(form)).await;
        assert_eq!(opened["attention"], "error", "{opened}");
        assert_eq!(opened["attentionSinceUnixMs"], since, "{opened}");
        drop(client);
        served.await.unwrap().unwrap();
    }
}

/// Why a turn failed goes only to a subscriber that asks for the failure form
/// (#4550): the reason, and the class and status the provider gave, which
/// stand in rows of their own before the failure. Its words stay here.
#[tokio::test]
async fn a_subscriber_that_asks_for_the_failure_form_hears_why_a_turn_failed() {
    let chat = chat_agent().await;
    let mut conversation = ChatConversation {
        binding: chat.binding.clone(),
        sequence: 0,
    };
    let cause = AgentTurnFailureCauseV1 {
        error: Some("overloaded".into()),
        status: Some(529),
        required_runtime_version: None,
    };
    let words = AgentTimelineItemBodyV1::Error {
        code: dure_app::AGENT_PROVIDER_ERROR_CODE_V1.into(),
        message: "API Error: 529 at /private/path".into(),
    };
    conversation
        .commit(
            &chat.state,
            vec![
                conversation.message("user-1", AgentTimelineMessageRoleV1::User, "Fix #12"),
                conversation.lifecycle("started-1", AgentTimelineLifecycleStateV1::TurnStarted),
                conversation.row("cause-1", cause.into_body("provider.claude")),
                conversation.row("words-1", words),
                conversation.lifecycle("failed-1", AgentTimelineLifecycleStateV1::TurnFailed),
            ],
        )
        .await;
    // Rows that follow without a new turn leave the reason as it was.
    let restarted = [
        ("exited-1", AgentTimelineLifecycleStateV1::SessionExited),
        ("ready-1", AgentTimelineLifecycleStateV1::SessionReady),
    ];
    let restarted = restarted.map(|(id, state)| conversation.lifecycle(id, state));
    conversation.commit(&chat.state, restarted.into()).await;
    let state = Arc::new(chat.state);
    let agent = &chat.binding.agent_id;
    let why = json!({ "reason": "provider_error", "error": "overloaded", "status": 529 });
    for (form, failure) in [(FAILURE_CAPABILITY, why), (SINCE_CAPABILITY, Value::Null)] {
        let (client, served, opened) = subscribe_activity(&state, agent, Some(form)).await;
        assert_eq!(opened["attention"], "error", "{opened}");
        assert_eq!(opened["turnFailure"], failure, "{opened}");
        assert!(!opened.to_string().contains("private"), "{opened}");
        drop(client);
        served.await.unwrap().unwrap();
    }
}

/// A turn Dure closed because nobody knows whether the agent has its prompt
/// says so itself, with the code its row has: a reader needs no other fact to
/// tell it from one that failed (#4817).
#[tokio::test]
async fn a_failure_no_one_confirmed_names_that_as_its_cause() {
    let code = dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE;
    for (row, failure) in [
        (code, json!({ "reason": "provider_error", "error": code })),
        (
            "codex_app_server_error",
            json!({ "reason": "provider_error" }),
        ),
    ] {
        let chat = chat_agent().await;
        let mut conversation = ChatConversation {
            binding: chat.binding.clone(),
            sequence: 0,
        };
        let words = AgentTimelineItemBodyV1::Error {
            code: row.into(),
            message: "words".into(),
        };
        conversation
            .commit(
                &chat.state,
                vec![
                    conversation.message("user-1", AgentTimelineMessageRoleV1::User, "Fix #12"),
                    conversation.lifecycle("started-1", AgentTimelineLifecycleStateV1::TurnStarted),
                    conversation.row("words-1", words),
                    conversation.lifecycle("failed-1", AgentTimelineLifecycleStateV1::TurnFailed),
                ],
            )
            .await;
        let state = Arc::new(chat.state);
        let (client, served, opened) =
            subscribe_activity(&state, &chat.binding.agent_id, Some(FAILURE_CAPABILITY)).await;
        assert_eq!(opened["turnFailure"], failure, "{opened}");
        drop(client);
        served.await.unwrap().unwrap();
    }
}

/// The wait form, the whole way over the backend's socket (#3475). A
/// subscriber that requires `agent_conversation.activity.wait.v1` is told
/// what a prompt waiting on a person waits on, in the record it opens with
/// and in each change, and is sent the record without it once a runtime
/// registers. One that doesn't require it opens with no wait.
#[tokio::test]
async fn a_subscriber_that_asks_for_the_wait_form_hears_what_a_prompt_waits_on() {
    let ChatAgent {
        _root,
        state,
        binding,
        ..
    } = chat_agent().await;
    state
        .agent_conversations
        .deliver_input(
            &dure_app::AgentStartTurnIntentV1 {
                schema_version: 1,
                interaction_session_id: binding.interaction_session_id.clone(),
                runtime: binding.runtime.clone(),
                turn_id: dure_app::AgentTurnIdV1::new("turn-queued").unwrap(),
                client_message_id: dure_app::AgentClientMessageIdV1::new("message-queued").unwrap(),
                input: "continue the work".into(),
                requested_at_ms: binding.updated_at_ms + 1,
            },
            None,
        )
        .await
        .unwrap();
    assert!(state.agent_conversation_runtimes.keep_login_failure(
        &binding,
        "managed_provider_credential_unavailable",
        Some("provider_account_login_untrusted"),
    ));
    let state = Arc::new(state);

    let (plain, plain_served, opened) = subscribe_activity(&state, &binding.agent_id, None).await;
    assert_eq!(opened["attention"], "error", "{opened}");
    assert!(opened.get("wait").is_none(), "{opened}");
    drop(plain);
    plain_served.await.unwrap().unwrap();

    let (mut client, served, opened) =
        subscribe_activity(&state, &binding.agent_id, Some(WAIT_CAPABILITY)).await;
    assert_eq!(
        opened["wait"],
        json!({
            "kind": "login",
            "code": "managed_provider_credential_unavailable",
            "check": "provider_account_login_untrusted",
        }),
        "{opened}"
    );

    // Recovery parks it another way: the change says what on now.
    assert!(state.agent_conversation_runtimes.keep_park(
        &binding,
        "managed_provider_stop_failed",
        crate::runtime_login_failures::WaitsFor::Resume,
    ));
    state
        .agent_conversations
        .publish_recovery_change(&binding.agent_id)
        .await
        .unwrap();
    let parked = next_record(&mut client, &binding.agent_id).await;
    assert_eq!(
        parked["wait"],
        json!({ "kind": "resume", "code": "managed_provider_stop_failed" }),
        "{parked}"
    );

    // A Resume that works: the next record waits on nobody, and says so by
    // carrying no wait.
    state
        .agent_conversation_runtimes
        .register(binding.clone(), Arc::new(UnansweredCommands))
        .unwrap();
    // As the continuation does for each conversation a registration
    // cleared (`pend_registered`).
    assert_eq!(
        state.agent_conversation_runtimes.take_cleared_waits(),
        std::slice::from_ref(&binding.agent_id)
    );
    state
        .agent_conversations
        .publish_recovery_change(&binding.agent_id)
        .await
        .unwrap();
    let change = next_record(&mut client, &binding.agent_id).await;
    assert_eq!(change["attention"], "none", "{change}");
    assert!(change.get("wait").is_none(), "{change}");
    drop(client);
    served.await.unwrap().unwrap();
}

/// A turn that a passing fault cut off is no error while recovery gets to
/// take it up (#4529). When it doesn't, the feed says so without another
/// change of the conversation.
#[tokio::test]
async fn a_passing_fault_nobody_repairs_becomes_an_error_by_itself() {
    let chat = chat_agent().await;
    let state = &chat.state;
    let (mut feed, _) = ActivityFeed::open_with(
        &state.store,
        Arc::clone(&state.agent_conversation_runtimes),
        state.agent_conversations.notifications(),
        Duration::ZERO,
    )
    .await
    .unwrap();
    let mut conversation = ChatConversation {
        binding: chat.binding.clone(),
        sequence: 0,
    };
    let ends_ms = now_ms().unwrap() + 1_000;
    let cut_at_ms = ends_ms - dure_app::PASSING_FAULT_DECIDED_WITHIN_MS;
    let rows = cut_off_turn(&conversation, cut_at_ms);
    conversation.commit(state, rows).await;
    let held = next_change(&mut feed, state).await;
    assert_eq!((held.activity, held.attention), ("waiting", "none"));
    let failed = next_change(&mut feed, state).await;
    assert_eq!(failed.attention, "error");
    assert_eq!(failed.attention_id.as_deref(), Some("cut-failed"));
    assert!(now_ms().unwrap() >= ends_ms);
    assert_quiet(&mut feed, state).await;
}
