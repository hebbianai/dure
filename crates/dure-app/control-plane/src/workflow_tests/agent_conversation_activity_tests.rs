//! The app's chat runtime tier (#732): one subscription reports what each
//! chat Agent on the backend is doing, from its committed conversation and
//! its runtime projection, without a pane open.
use super::child_limit_stop_tests::limited_turn;
use super::child_result_delivery_tests::ChatConversation;
use super::*;
use crate::agent_conversation_activity::{
    ActivityEvent, ActivityFeed, ActivityLifecycle, AgentActivityV1,
};
use dure_app::{
    AgentPendingRequestKindV1, AgentTimelineItemBodyV1, AgentTimelineLifecycleStateV1,
    AgentTimelineMessageRoleV1,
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
        timeline_epoch: binding.timeline_epoch.clone(),
        turn_completed_sequence: turn_completed_sequence.into(),
        background_work: None,
        reason_code: None,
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
        reading(
            binding,
            ActivityLifecycle::Running,
            "waiting",
            "approval_required",
            Some("permission-1"),
            "0"
        )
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
        reading(
            binding,
            ActivityLifecycle::Running,
            "waiting",
            "input_required",
            Some("question-2"),
            "0"
        )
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
    // the last finished turn.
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
        reading(
            binding,
            ActivityLifecycle::Running,
            "waiting",
            "error",
            Some("failed-2"),
            &completed.to_string()
        )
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
fn session_row(session: &WorkflowSessionGenerationV1, health: &str) -> Value {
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
}

/// The `chatRuntime` `attach` adds to the live row of `relay`.
async fn listed_chat_runtime(state: &ServiceState, relay: &WorkflowSessionGenerationV1) -> Value {
    let mut rows = vec![session_row(relay, "healthy")];
    crate::session_chat_runtime::attach(state, &mut rows).await;
    rows[0]["chatRuntime"].take()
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
    // What it read before: a prompt that waits is work.
    assert_eq!(read().await.activity, "working");
    assert_eq!(
        listed_chat_runtime(&state, &relay).await,
        chat_runtime_row(&binding, "working")
    );

    assert!(
        state
            .agent_conversation_runtimes
            .keep_login_failure(&binding, "codex_app_server_credential_stale")
    );
    let login = format!(
        "login:{}:message-queued",
        binding.runtime.runtime_generation
    );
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
        state.agent_conversation_runtimes.login_failure(&binding),
        None
    );

    // Signed in again, the next attach registers a runtime: the prompt that
    // waited is work again, still queued for it.
    assert!(
        state
            .agent_conversation_runtimes
            .keep_login_failure(&moved, "codex_app_server_credential_unavailable")
    );
    assert_eq!(read().await.attention, "error");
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
        state.agent_conversation_runtimes.take_cleared_logins(),
        std::slice::from_ref(&binding.agent_id)
    );
}

/// Over the live subscription socket, an older client requesting only
/// `agent_conversation.activity.v1` never receives `reasonCode` (so strict v1
/// parsers never drop snapshots or change events), while a client negotiating
/// `agent_conversation.activity.reason_code.v1` receives it (#3475).
#[tokio::test]
async fn activity_subscription_gates_reason_code_by_capability() {
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _};

    let ChatAgent {
        _root,
        mut state,
        binding,
        ..
    } = chat_agent().await;
    state.subscription_slots = Arc::new(tokio::sync::Semaphore::new(4));
    let state = Arc::new(state);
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

    let open = |capability: &'static str, request_id: &'static str| {
        let state = Arc::clone(&state);
        async move {
            let request = json!({
                "schemaVersion": 1,
                "apiVersion": BACKEND_PROTOCOL_API,
                "kind": BACKEND_REQUEST_KIND,
                "requestId": request_id,
                "operation": crate::agent_conversation_activity::SUBSCRIBE_OPERATION,
                "expected": {
                    "backendId": state.descriptor.backend_id,
                    "generation": state.descriptor.generation,
                    "protocol": {
                        "minimum": { "major": 1, "minor": 0 },
                        "maximum": { "major": 1, "minor": 0 }
                    },
                    "requiredCapabilities": [capability, crate::PERSISTENT_CONNECTION_CAPABILITY]
                },
                "body": { "schemaVersion": 1 },
                "connection": { "mode": "persistent_v1" },
            });
            let (client, server) = tokio::net::UnixStream::pair().unwrap();
            tokio::spawn(handle_connection(Arc::clone(&state), server));
            let mut client = tokio::io::BufReader::new(client);
            let mut line = serde_json::to_vec(&request).unwrap();
            line.push(b'\n');
            client.get_mut().write_all(&line).await.unwrap();
            let mut opening = String::new();
            client.read_line(&mut opening).await.unwrap();
            let opening: Value = serde_json::from_str(&opening).unwrap();
            (opening, client)
        }
    };

    // Open both subscribers while the runtime is healthy (no login failure yet).
    let (older_working, mut older_stream) =
        open("agent_conversation.activity.v1", "older-1").await;
    let (newer_working, mut newer_stream) = open(
        crate::agent_conversation_activity::REASON_CODE_CAPABILITY,
        "newer-1",
    )
    .await;
    assert_eq!(older_working["result"]["agents"][0]["activity"], "working");
    assert_eq!(newer_working["result"]["agents"][0]["activity"], "working");

    // Recording a login failure announces a change event: older clients omit
    // `reasonCode`, negotiated clients receive it.
    assert!(
        state
            .agent_conversation_runtimes
            .keep_login_failure(&binding, "codex_app_server_credential_stale")
    );
    state
        .agent_conversations
        .publish_recovery_change(&binding.agent_id)
        .await
        .unwrap();

    async fn read_event(stream: &mut tokio::io::BufReader<tokio::net::UnixStream>) -> Value {
        use tokio::io::AsyncBufReadExt as _;
        let mut line = String::new();
        tokio::time::timeout(Duration::from_secs(10), stream.read_line(&mut line))
            .await
            .expect("an event within 10 s")
            .unwrap();
        serde_json::from_str::<Value>(&line).unwrap()["event"].clone()
    }
    let changed_older = read_event(&mut older_stream).await;
    let changed_newer = read_event(&mut newer_stream).await;
    assert_eq!(changed_older["changes"][0]["activity"], "waiting");
    assert_eq!(changed_older["changes"][0]["attention"], "error");
    assert!(
        changed_older["changes"][0].get("reasonCode").is_none(),
        "{changed_older}"
    );
    assert_eq!(changed_newer["changes"][0]["activity"], "waiting");
    assert_eq!(changed_newer["changes"][0]["attention"], "error");
    assert_eq!(
        changed_newer["changes"][0]["reasonCode"],
        "codex_app_server_credential_stale"
    );

    // Opening new subscriptions while the failure is active obeys the same gate
    // on the opening snapshot.
    drop((older_stream, newer_stream));
    let (older_opening, mut older_stream) =
        open("agent_conversation.activity.v1", "older-2").await;
    let (newer_opening, mut newer_stream) = open(
        crate::agent_conversation_activity::REASON_CODE_CAPABILITY,
        "newer-2",
    )
    .await;
    let older_agent = &older_opening["result"]["agents"][0];
    assert_eq!(older_agent["activity"], "waiting", "{older_opening}");
    assert_eq!(older_agent["attention"], "error");
    assert!(older_agent.get("reasonCode").is_none(), "{older_opening}");
    let newer_agent = &newer_opening["result"]["agents"][0];
    assert_eq!(newer_agent["activity"], "waiting", "{newer_opening}");
    assert_eq!(newer_agent["attention"], "error");
    assert_eq!(
        newer_agent["reasonCode"],
        "codex_app_server_credential_stale"
    );

    // Registering a runtime clears the failure and omits `reasonCode` again.
    state
        .agent_conversation_runtimes
        .register(binding.clone(), Arc::new(UnansweredCommands))
        .unwrap();
    state
        .agent_conversations
        .publish_recovery_change(&binding.agent_id)
        .await
        .unwrap();
    let cleared_older = read_event(&mut older_stream).await;
    let cleared_newer = read_event(&mut newer_stream).await;
    assert_eq!(cleared_older["changes"][0]["activity"], "working");
    assert_eq!(cleared_newer["changes"][0]["activity"], "working");
    assert!(cleared_newer["changes"][0].get("reasonCode").is_none());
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
