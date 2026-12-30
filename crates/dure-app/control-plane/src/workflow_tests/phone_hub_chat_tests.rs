//! The backend's phone hub lists and drives this backend's own chat agents,
//! with no desktop app to name them (#1246).
use super::child_result_delivery_tests::{chat_coordinator, spawn_linked_child};
use super::*;
use crate::agent_conversation::{AgentProviderCommandFuture, AgentProviderCommands};
use crate::phone_hub::test_support::{Phone, operation, relay, turn_on, wait_registered};
use dure_app::{
    AgentClientMessageIdV1, AgentInputReceiptV1, AgentPendingRequestKindV1,
    AgentQueuedTurnStore as _, AgentStartTurnIntentV1, AgentTimelineLifecycleStateV1,
    AgentTimelineMessageRoleV1, AgentTurnEffectStateV1,
};
use dure_hub_protocol::agent_chat::{
    AgentChatActionState, AgentChatDelivery, AgentChatItem, AgentChatRefusal,
    HubAgentChatActionResult, HubAgentChatTimelineResult, HubAgentChatWatchEvent,
};
use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::watch::WatchSignal;
use dure_phone_hub::host::THIS_BOX_ID;
use dure_phone_hub::test_phone;
use tokio::time::Duration;

const AGENT: &str = "chat-coordinator";

/// The backend with its hub on and a phone paired, as the backend that may
/// change agents.
pub(super) async fn hosted(mut state: ServiceState) -> (Arc<ServiceState>, Phone) {
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    let backend = Arc::downgrade(&state);
    state.phone_hub.host(backend).await.unwrap();
    turn_on(&state.phone_hub, &relay()).await;
    let phone = Phone::pair(&state.phone_hub).await;
    (state, phone)
}

async fn timeline(phone: &Phone) -> HubAgentChatTimelineResult {
    phone
        .ask(HubRequest::AgentChatTimelineV1 {
            box_id: THIS_BOX_ID.into(),
            agent_id: AGENT.into(),
            before: None,
            limit: None,
            person_views: None,
        })
        .await
}

async fn send(phone: &Phone, action_id: &str, text: &str) -> HubAgentChatActionResult {
    send_to(phone, AGENT, action_id, text).await
}

pub(super) async fn send_to(
    phone: &Phone,
    agent_id: &str,
    action_id: &str,
    text: &str,
) -> HubAgentChatActionResult {
    phone
        .ask(HubRequest::AgentChatSendV1 {
            box_id: THIS_BOX_ID.into(),
            agent_id: agent_id.into(),
            action_id: action_id.into(),
            text: text.into(),
        })
        .await
}

/// A phone that has a chat open is cut off at once when it is removed, alone or
/// with all of a server's phones, and whoever does it waits no longer.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn a_removed_phones_open_watch_ends_at_once() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    let (_conversation, _provider) = chat_coordinator(&state).await;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    state.phone_hub.host(Arc::downgrade(&state)).await.unwrap();
    let hub = async |name: &str, body: Value| operation(&state.phone_hub, name, body).await;
    let on = json!({ "schemaVersion": 1, "relayEndpoint": relay(), "host": true });
    hub("phone_hub.enable", on).await;
    let mut watches = Vec::new();
    for name in ["Pixel", "iPhone"] {
        let code = hub(
            "phone_hub.draw_code",
            json!({ "schemaVersion": 1, "label": name }),
        )
        .await;
        wait_registered(&state.phone_hub).await;
        let phone = Phone::redeeming(&code, name).await.unwrap();
        let (opened, open) = tokio::sync::oneshot::channel();
        let device_id = phone.field("deviceId").to_owned();
        let watch = tokio::task::spawn_blocking(move || {
            let mut stream = phone.connect(HubRequest::AgentChatWatchV1 {
                box_id: THIS_BOX_ID.into(),
                agent_id: AGENT.into(),
            });
            let first = test_phone::answer::<HubAgentChatWatchEvent>(&mut stream).unwrap();
            opened.send(first.signal).unwrap();
            while test_phone::answer::<HubAgentChatWatchEvent>(&mut stream).is_ok() {}
        });
        assert_eq!(open.await.unwrap(), WatchSignal::Watching);
        watches.push((device_id, watch));
    }
    let (last, (one, watch)) = (watches.pop().unwrap().1, watches.pop().unwrap());
    let soon = Duration::from_secs(5);
    hub(
        "phone_hub.revoke",
        json!({ "schemaVersion": 1, "deviceId": one }),
    )
    .await;
    tokio::time::timeout(soon, watch)
        .await
        .expect("cut off")
        .unwrap();
    assert!(!last.is_finished(), "the other one goes on");
    let off = hub(
        "phone_hub.disable",
        json!({ "schemaVersion": 1, "host": true }),
    );
    tokio::time::timeout(soon, off)
        .await
        .expect("it doesn't wait for a quiet watch");
    tokio::time::timeout(soon, last)
        .await
        .expect("cut off")
        .unwrap();
    state.phone_hub.shutdown().await;
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn a_phone_lists_reads_watches_and_messages_a_chat_agent_with_no_app() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (mut conversation, provider) = chat_coordinator(&state).await;
    let (state, phone) = hosted(state).await;

    // List: by the name this backend records, on this box.
    let listed = phone.catalog().await.chat_sessions;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].agent_id, AGENT);
    assert_eq!(listed[0].display_title.as_deref(), Some("Chat coordinator"));
    assert_eq!(listed[0].provider_id, "codex");
    assert_eq!(listed[0].box_id, THIS_BOX_ID);
    assert!(listed[0].watch);

    // Watch, then read: a change is told, and the read shows it.
    let (told, signals) = std::sync::mpsc::channel();
    std::thread::spawn({
        let phone = phone.clone();
        move || {
            let mut stream = phone.connect(HubRequest::AgentChatWatchV1 {
                box_id: THIS_BOX_ID.into(),
                agent_id: AGENT.into(),
            });
            while let Ok(event) = test_phone::answer::<HubAgentChatWatchEvent>(&mut stream) {
                if told.send(event.signal).is_err() {
                    return;
                }
            }
        }
    });
    let (signals, opened) = next_signal(signals).await;
    assert_eq!(opened, WatchSignal::Watching);
    conversation
        .commit(
            &state,
            vec![conversation.message(
                "answer-1",
                AgentTimelineMessageRoleV1::Assistant,
                "The menu is fixed.",
            )],
        )
        .await;
    let (_signals, changed) = next_signal(signals).await;
    assert_eq!(changed, WatchSignal::Changed);
    let read = timeline(&phone).await.timeline.expect("a timeline");
    assert!(
        read.items.iter().any(
            |item| matches!(item, AgentChatItem::Message { text, .. } if text == "The menu is fixed.")
        ),
        "{read:?}"
    );

    // Send: the provider starts the turn, and the same press sends it once.
    for _ in 0..2 {
        let sent = send(&phone, "press-1", "Run the tests again").await;
        assert_eq!(sent.state, AgentChatActionState::Done, "{sent:?}");
        assert_eq!(sent.delivery, Some(AgentChatDelivery::Started));
    }
    assert_eq!(provider.inputs(), ["Run the tests again"]);

    // An agent that was stopped is no longer offered, and takes no message.
    conversation.stop(&state).await;
    assert_eq!(phone.catalog().await.chat_sessions, []);
    let refused = send(&phone, "press-2", "Are you there?").await;
    assert_eq!(refused.code, Some(AgentChatRefusal::AgentNotFound));
    assert_eq!(provider.inputs(), ["Run the tests again"]);
    state.phone_hub.shutdown().await;
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn one_chat_alert_press_reaches_the_provider_once_even_when_the_answers_race() {
    use crate::phone_hub::test_support::phone_registry;
    use dure_hub_protocol::{
        agent_chat::AgentChatAnswer,
        allow::{ALLOW_ONCE, AllowShown},
    };

    for race in [false, true] {
        let (_root, state, _, _) = fixture(Vec::new()).await;
        let (mut conversation, provider) = chat_coordinator(&state).await;
        *provider.answers.lock().unwrap() = Some(Vec::new());
        let mut ask = conversation.ask("permission-1", AgentPendingRequestKindV1::Permission);
        let dure_app::AgentTimelineMutationV1::PutPending { request } = &mut ask else {
            unreachable!()
        };
        request.payload =
            json!({"toolName":"Bash","input":{"command":"ls"},"presentation":{"whole":true}});
        conversation.commit(&state, vec![ask]).await;
        let (state, phone) = hosted(state).await;
        let page = timeline(&phone).await.timeline.unwrap();
        assert_eq!(page.pending[0].request_id, "permission-1");
        assert_eq!(
            page.interaction_session_id.as_deref(),
            Some(conversation.binding.interaction_session_id.as_str())
        );
        let registry = phone_registry(&state.phone_hub).await;
        assert!(
            registry
                .decide_answers(phone.field("deviceId"), true)
                .unwrap()
        );
        let press = |allow: bool| {
            phone.ask::<HubAgentChatActionResult>(HubRequest::AgentChatAlertAnswerV1 {
                interaction_session_id: page.interaction_session_id.clone().unwrap(),
                box_id: THIS_BOX_ID.into(),
                agent_id: AGENT.into(),
                action_id: "alert-1".into(),
                request_id: "permission-1".into(),
                answer: AgentChatAnswer::Permission {
                    allow,
                    shown: allow.then(|| AllowShown {
                        scope: ALLOW_ONCE.into(),
                        partial: false,
                        rule: None,
                        files: false,
                        diffs: false,
                    }),
                },
            })
        };
        let (first, second) = if race {
            tokio::join!(press(true), press(false))
        } else {
            (press(true).await, press(true).await)
        };
        let allowed = first.state == AgentChatActionState::Done;
        if race {
            assert_ne!(
                allowed,
                second.state == AgentChatActionState::Done,
                "{first:?} {second:?}"
            );
        } else {
            assert!(allowed, "{first:?}");
        }
        assert_eq!(
            *provider.answers.lock().unwrap(),
            Some(vec![
                json!({"decision": if allowed { "allow" } else { "deny" }})
            ])
        );
        state.phone_hub.shutdown().await;
    }
}

/// A pause the person caused, by declining or by their Pause, holds an
/// agent's change of its goal until the person writes to it again (#2239).
/// Their message from their paired phone, through this backend's hub, lifts
/// it. An agent's or a scheduled run's message, which the backend's inbox
/// gives the agent, does not.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn the_persons_message_from_their_phone_lifts_their_pause_and_an_inbox_one_does_not() {
    use super::agent_goal_tests::{agent_puts, person_answers_no, put};
    for cause in ["decline", "pause"] {
        for from in ["phone", "inbox"] {
            let (_root, state, _, _) = fixture(Vec::new()).await;
            let (mut conversation, provider) = chat_coordinator(&state).await;
            let (state, phone) = hosted(state).await;
            put(&state, AGENT, 0, "active").await;
            let revision = if cause == "decline" {
                let permission = dure_app::AgentPendingRequestKindV1::Permission;
                let asked = conversation.ask("permission-1", permission);
                conversation.commit(&state, vec![asked]).await;
                let binding = conversation.binding.clone();
                person_answers_no(
                    &state,
                    binding.interaction_session_id,
                    binding.runtime,
                    dure_app::AgentInteractionRequestIdV1::new("permission-1").unwrap(),
                    AgentClientMessageIdV1::new("child-message").unwrap(),
                )
                .await;
                1
            } else {
                assert_eq!(put(&state, AGENT, 1, "paused").await["status"], "paused");
                2
            };
            let kept = agent_puts(&state, AGENT, revision, "active").await;
            assert_eq!(kept["status"], "paused", "{cause}");
            if from == "phone" {
                let sent = send(&phone, "press-1", "Write it to the other folder instead").await;
                assert_eq!(sent.delivery, Some(AgentChatDelivery::Started), "{sent:?}");
            } else {
                let binding = &conversation.binding;
                let message = "Your scheduled run work-5 finished".to_string();
                let intent =
                    crate::agent_inbox::input_intent(binding, "inbox-1".into(), message).unwrap();
                let conversations = &state.agent_conversations;
                conversations.deliver_input(&intent, None).await.unwrap();
                let started = conversations.start_queued_turn(binding).await.unwrap();
                assert!(started.is_some());
            }
            assert_eq!(provider.inputs().len(), 1, "{cause} {from}");
            let revision = kept["revision"].as_u64().unwrap();
            let next = agent_puts(&state, AGENT, revision, "active").await;
            let expected = if from == "phone" { "active" } else { "paused" };
            assert_eq!(next["status"], expected, "{cause} {from}: {next}");
            state.phone_hub.shutdown().await;
        }
    }
}

/// An agent whose provider ended keeps its place: the message waits in its
/// conversation, which is what makes the backend start the provider again.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn a_chat_agent_whose_provider_ended_is_still_listed_and_keeps_the_message() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (conversation, provider) = chat_coordinator(&state).await;
    let (state, phone) = hosted(state).await;
    let binding = &conversation.binding;
    assert!(
        state
            .agent_conversation_runtimes
            .retire(&binding.interaction_session_id, &binding.runtime)
            .unwrap()
    );

    assert_eq!(phone.catalog().await.chat_sessions.len(), 1);
    let sent = send(&phone, "press-1", "Run the tests again").await;
    assert_eq!(
        sent.delivery,
        Some(AgentChatDelivery::Relaunching),
        "{sent:?}"
    );
    assert!(provider.inputs().is_empty());
    let queued = state.store.agents_with_queued_turns().await.unwrap();
    assert_eq!(queued, std::slice::from_ref(&binding.agent_id));
    state.phone_hub.shutdown().await;
}

/// How a busy agent's provider does not take a message into its running turn.
#[derive(Clone, Copy, Debug)]
enum NoSteer {
    /// It has no mid-turn channel, as Pi and OpenCode have none: the backend
    /// refuses the steer before it records anything.
    Channel,
    /// It refuses the steer it was given, with this code. The conversation
    /// keeps that steer, failed.
    Refused(&'static str),
}

/// A message to a busy agent whose provider does not take it mid-turn waits
/// in the conversation's queue, and a second press of it does not queue it
/// again (#1814). It waits under its own ID, or under the second one a steer
/// its provider refused leaves it (#2133).
async fn a_busy_agent_queues_the_message(no_steer: NoSteer) {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (mut conversation, provider) = chat_coordinator(&state).await;
    match no_steer {
        NoSteer::Channel => provider.lack_steering(),
        NoSteer::Refused(code) => provider.refuse_steers(code),
    }
    conversation
        .commit(
            &state,
            vec![
                conversation.message("user-1", AgentTimelineMessageRoleV1::User, "Fix the build"),
                conversation.lifecycle("started-1", AgentTimelineLifecycleStateV1::TurnStarted),
            ],
        )
        .await;
    let (state, phone) = hosted(state).await;

    for _ in 0..2 {
        let sent = send(&phone, "press-1", "Then run lint").await;
        assert_eq!(
            sent.state,
            AgentChatActionState::Done,
            "{no_steer:?}: {sent:?}"
        );
        assert_eq!(
            sent.delivery,
            Some(AgentChatDelivery::Queued),
            "{no_steer:?}"
        );
    }
    let session = &conversation.binding.interaction_session_id;
    let queue = state
        .store
        .read_queued_agent_turns(session, 0)
        .await
        .unwrap();
    assert_eq!(queue.inputs.len(), 1, "{no_steer:?}");
    let queued_as = match no_steer {
        NoSteer::Channel => "phone-message-press-1",
        NoSteer::Refused(_) => "phone-message-press-1-queued",
    };
    assert_eq!(queue.inputs[0].client_message_id.as_str(), queued_as);
    assert_eq!(queue.inputs[0].preview, "Then run lint");
    let steer = state
        .store
        .inspect_agent_input(
            session,
            &AgentClientMessageIdV1::new("phone-message-press-1").unwrap(),
        )
        .await
        .unwrap();
    match no_steer {
        NoSteer::Channel => assert!(
            matches!(&steer, Some(AgentInputReceiptV1::Queued { .. })),
            "{steer:?}"
        ),
        NoSteer::Refused(_) => assert!(
            matches!(&steer, Some(AgentInputReceiptV1::Turn { receipt }) if receipt.state == AgentTurnEffectStateV1::Failed),
            "{steer:?}"
        ),
    }
    assert!(provider.inputs().is_empty());
    assert!(provider.steered().is_empty());
    state.phone_hub.shutdown().await;
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn a_message_to_a_busy_agent_without_a_mid_turn_channel_waits_in_its_queue() {
    a_busy_agent_queues_the_message(NoSteer::Channel).await;
}

/// The issue's case: the conversation keeps the refused steer, and the queue
/// takes no ID that already has a turn effect.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn a_message_whose_steer_was_refused_as_unsupported_waits_in_its_queue() {
    a_busy_agent_queues_the_message(NoSteer::Refused("steer_unsupported")).await;
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn a_message_whose_steer_came_as_the_turn_ended_waits_in_its_queue() {
    a_busy_agent_queues_the_message(NoSteer::Refused("turn_not_running")).await;
}

/// The list reads each Agent's runtime only for those that may be on chat, so
/// a computer with many finished conversations answers as fast as one with
/// none. An Agent between runtimes is still one of them.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn only_agents_that_may_be_on_chat_are_read_for_the_list() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let possible = async || {
        let agents = state.store.possible_chat_agents().await.unwrap();
        agents
            .into_iter()
            .map(|agent| agent.agent_id.to_string())
            .collect::<Vec<_>>()
    };
    let (conversation, _) = chat_coordinator(&state).await;
    assert_eq!(possible().await, [AGENT]);

    // An Agent that moved to a terminal keeps its conversation's record.
    let selection = state
        .store
        .agent_runtime_selection(&conversation.binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    let terminal = AgentIdV1::new("in-a-terminal").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: terminal.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: selection.provider_id.clone(),
            display_name: "In a terminal".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    state
        .store
        .create_agent_interaction(&AgentInteractionBindingV1 {
            agent_id: terminal.clone(),
            interaction_session_id: AgentInteractionSessionIdV1::new("left-behind").unwrap(),
            timeline_epoch: AgentTimelineEpochV1::new("left-behind").unwrap(),
            ..conversation.binding.clone()
        })
        .await
        .unwrap();
    state
        .store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            agent_id: terminal,
            interaction_profile: AgentInteractionProfileV1::NativeCli,
            ..selection
        })
        .await
        .unwrap();
    assert_eq!(possible().await, [AGENT]);

    conversation.stop(&state).await;
    assert!(possible().await.is_empty());
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn an_agent_whose_runtime_is_changing_may_be_on_chat() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (agent_id, _) = admit_structured_to_native_transition(&state).await;
    let possible = state.store.possible_chat_agents().await.unwrap();
    assert_eq!(possible.len(), 1);
    assert_eq!(possible[0].agent_id, agent_id);
}

/// A terminal Agent that ran on chat once keeps that conversation's record.
/// While it changes from one terminal to another (it hibernates, or takes
/// another model) no chat runtime comes: a message would wait forever.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn a_terminal_agent_with_an_old_conversation_is_never_on_chat_while_it_changes() {
    let (_root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    prepare_exact_session_run(&state).await;
    let (terminal, _repository) = spawn_linked_child(&state).await;
    let agent_id = terminal.plan.agent_id.clone();
    let source = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    state
        .store
        .create_agent_interaction(&AgentInteractionBindingV1 {
            schema_version: 1,
            interaction_session_id: AgentInteractionSessionIdV1::new("old-chat").unwrap(),
            agent_id: agent_id.clone(),
            provider_id: source.provider_id.clone(),
            execution_profile: source.execution_profile.clone(),
            provider_conversation_ref: None,
            runtime: AgentProviderRuntimeFenceV1 {
                runtime_generation: "old-chat-runtime".into(),
                provider_epoch: "old-chat-provider".into(),
            },
            timeline_epoch: AgentTimelineEpochV1::new("old-chat").unwrap(),
            binding_revision: 1,
            history_complete: true,
            created_at_ms: 10,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    let at_ms = source.updated_at_ms + 1;
    state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: OperationIdV1::new("terminal-to-terminal").unwrap(),
            idempotency_key: "terminal-to-terminal-key".into(),
            source: source.clone(),
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli { authority },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::fresh(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            target_execution_profile: source.execution_profile.clone(),
            target_launch_selection: Some(dure_app::AgentRuntimeLaunchSelectionV1 {
                model: Some(dure_app::AgentSpawnModelSelectionV1::parse("another-model").unwrap()),
                effort: None,
                permission_mode: None,
            }),
            workspace_move: None,
            requested_at_ms: at_ms,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();

    assert!(state.store.possible_chat_agents().await.unwrap().is_empty());
    assert!(
        crate::agent_conversation_outcome::chat_runtime(&state.store, &agent_id)
            .await
            .unwrap()
            .is_none()
    );
    let (state, phone) = hosted(state).await;
    assert_eq!(phone.catalog().await.chat_sessions, []);
    let refused = send_to(&phone, agent_id.as_str(), "press-1", "Are you there?").await;
    assert_eq!(
        refused.code,
        Some(AgentChatRefusal::AgentNotFound),
        "{refused:?}"
    );
    assert!(
        state
            .store
            .agents_with_queued_turns()
            .await
            .unwrap()
            .is_empty()
    );
    state.phone_hub.shutdown().await;
}

/// A provider that takes each turn and never answers for it.
#[derive(Default)]
struct StalledCommands {
    started: AtomicUsize,
}

impl AgentProviderCommands for StalledCommands {
    fn start_turn<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        _: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        self.started.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::pending())
    }

    fn answer_pending<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        _: &'a dure_app::AgentPendingAnswerIntentV1,
        _: &'a dure_app::AgentPendingRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(std::future::pending())
    }

    fn interrupt_turn<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        _: &'a dure_app::AgentInterruptTurnRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(std::future::pending())
    }
}

/// A provider that never answers holds neither the phone nor the hub: the
/// phone is told that the message is not confirmed, a second press does not
/// send it again, and the hub still turns off.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn a_provider_that_never_answers_holds_neither_the_phone_nor_the_hub() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    let (conversation, _) = chat_coordinator(&state).await;
    let stalled = Arc::new(StalledCommands::default());
    state
        .agent_conversation_runtimes
        .register(conversation.binding.clone(), stalled.clone())
        .unwrap();
    state.phone_hub.chat_deadline = Duration::from_secs(1);
    let (state, phone) = hosted(state).await;

    let pressed = std::time::Instant::now();
    for _ in 0..2 {
        let sent = send(&phone, "press-1", "Are you there?").await;
        assert_eq!(sent.state, AgentChatActionState::Unknown, "{sent:?}");
    }
    assert!(pressed.elapsed() < Duration::from_secs(8));
    assert_eq!(stalled.started.load(Ordering::SeqCst), 1);
    tokio::time::timeout(Duration::from_secs(5), state.phone_hub.shutdown())
        .await
        .expect("the hub waits for the provider");
}

/// While another backend takes over, this one still answers phones, and
/// changes no agent: the desktop's same request is refused too. The same press
/// works once a backend may write again.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn a_backend_that_is_being_replaced_takes_no_message_from_a_phone() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (_conversation, provider) = chat_coordinator(&state).await;
    let (state, phone) = hosted(state).await;
    let mut replacement = state.descriptor.clone();
    replacement.generation = random_generation().unwrap();
    write_descriptor(&state.canonical_descriptor_path, &replacement).unwrap();
    assert!(!state.is_mutation_authority());

    assert!(timeline(&phone).await.timeline.is_some());
    let refused = send(&phone, "press-1", "Run the tests").await;
    assert_eq!(refused.state, AgentChatActionState::Refused, "{refused:?}");
    assert_eq!(refused.code, Some(AgentChatRefusal::Unavailable));
    assert!(provider.inputs().is_empty());
    let queued = state.store.agents_with_queued_turns().await.unwrap();
    assert!(queued.is_empty());

    write_descriptor(&state.canonical_descriptor_path, &state.descriptor).unwrap();
    let sent = send(&phone, "press-1", "Run the tests").await;
    assert_eq!(sent.delivery, Some(AgentChatDelivery::Started), "{sent:?}");
    assert_eq!(provider.inputs(), ["Run the tests"]);
    state.phone_hub.shutdown().await;
}

/// An agent whose records do not agree is not read as one that is not there:
/// the phone is told the list may be short, and still gets the others.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn an_agent_that_cannot_be_read_is_reported_beside_the_others() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (conversation, _) = chat_coordinator(&state).await;
    let selection = state
        .store
        .agent_runtime_selection(&conversation.binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    let unreadable = AgentIdV1::new("unreadable").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: unreadable.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: selection.provider_id.clone(),
            display_name: "Unreadable".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    state
        .store
        .create_agent_interaction(&AgentInteractionBindingV1 {
            agent_id: unreadable.clone(),
            interaction_session_id: AgentInteractionSessionIdV1::new("unreadable").unwrap(),
            timeline_epoch: AgentTimelineEpochV1::new("unreadable").unwrap(),
            execution_profile: AgentExecutionProfileV1::CredentialReference {
                reference_id: "another-account".into(),
                credential_generation: None,
            },
            ..conversation.binding.clone()
        })
        .await
        .unwrap();
    state
        .store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            agent_id: unreadable.clone(),
            ..selection
        })
        .await
        .unwrap();
    assert!(
        crate::agent_conversation_outcome::chat_runtime(&state.store, &unreadable)
            .await
            .is_err()
    );
    let (state, phone) = hosted(state).await;

    let catalog = phone.catalog().await;
    assert_eq!(catalog.chat_sessions.len(), 1);
    assert_eq!(catalog.chat_sessions[0].agent_id, AGENT);
    assert!(
        catalog
            .unreachable
            .iter()
            .any(|unread| unread.detail.contains("could not read its chat agents")),
        "{:?}",
        catalog.unreachable
    );
    state.phone_hub.shutdown().await;
}

async fn next_signal(
    signals: std::sync::mpsc::Receiver<WatchSignal>,
) -> (std::sync::mpsc::Receiver<WatchSignal>, WatchSignal) {
    tokio::task::spawn_blocking(move || {
        let signal = signals
            .recv_timeout(Duration::from_secs(10))
            .expect("the watch tells the phone");
        (signals, signal)
    })
    .await
    .unwrap()
}

/// The hub's way to this backend's real conversation, with something done
/// right before the first request for an operation goes in, as another thread
/// of the hub does it.
struct Interleaved {
    state: Arc<ServiceState>,
    runtime: tokio::runtime::Handle,
    before: std::sync::Mutex<Vec<Before>>,
}

/// What is done right before the first request for an operation goes in.
type Before = (&'static str, Box<dyn FnOnce() + Send>);

impl dure_phone_hub::host::ChatAgents for Interleaved {
    fn list(
        &self,
        _: &dure_phone_hub::layout::SidebarLayout,
        _: Duration,
    ) -> dure_phone_hub::host::ListedChats {
        unreachable!("no phone lists")
    }

    fn find(
        &self,
        agent_id: &str,
        _: Duration,
    ) -> Result<Option<dure_phone_hub::layout::ChatAgent>, String> {
        Ok(Some(dure_phone_hub::layout::ChatAgent {
            agent_id: agent_id.into(),
            backend_profile_id: dure_phone_hub::host::LOCAL_PROFILE.into(),
            provider_id: "codex".into(),
            name: None,
            rest: None,
            ended: false,
            runs_on: None,
        }))
    }
}

impl dure_phone_hub::agent_chat::ChatBackend for Interleaved {
    fn request(
        &self,
        _: &str,
        operation: &str,
        body: Value,
        _: Duration,
        hint: Option<dure_phone_hub::agent_chat::ChatHint>,
        _: dure_phone_hub::permission::Asks<'_>,
    ) -> Result<Value, dure_phone_hub::agent_chat::BackendFailure> {
        let first = {
            let mut before = self.before.lock().unwrap();
            let at = before.iter().position(|(at, _)| *at == operation);
            at.map(|at| before.remove(at).1)
        };
        if let Some(first) = first {
            first();
        }
        let conversations = &self.state.agent_conversations;
        let form = crate::agent_conversation_api::ReadForm::V7;
        let origin = hint.and_then(dure_phone_hub::agent_chat::ChatHint::input_origin);
        self.runtime
            .block_on(conversations.dispatch_as(operation, &body, form, origin))
            .expect("a conversation operation")
            .map_err(|error| dure_phone_hub::agent_chat::BackendFailure {
                code: error.code().into(),
                message: "refused".into(),
            })
    }

    fn subscribe(
        &self,
        _: &str,
        _: Value,
        _: Duration,
    ) -> Result<dure_phone_hub::agent_chat::ChatChanges, dure_phone_hub::agent_chat::BackendFailure>
    {
        unreachable!("no phone watches")
    }
}

/// The phone's connection drops in the middle of a press, and it sends the
/// same press again while the hub still works on the first (#2133): a turn
/// starts, and the second press steers into it before the first reaches the
/// backend. The backend finds the message under the press's IDs, and the
/// agent hears it once.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn the_same_press_sent_again_before_the_first_reaches_the_backend_is_heard_once() {
    use dure_phone_hub::agent_chat::{AgentChatSink as _, BackendAgentChats, ChatAction};
    use dure_phone_hub::permission::PhonePermission;

    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (mut conversation, provider) = chat_coordinator(&state).await;
    let session = conversation.binding.interaction_session_id.clone();
    let state = Arc::new(state);
    let backend = Arc::new(Interleaved {
        state: Arc::clone(&state),
        runtime: tokio::runtime::Handle::current(),
        before: std::sync::Mutex::default(),
    });
    let chats = Arc::new(BackendAgentChats {
        agents: backend.clone(),
        backend: backend.clone(),
        now_ms: || 1_000,
        deadline: Duration::from_secs(30),
        context_backoff: Default::default(),
    });
    let press = {
        let chats = Arc::clone(&chats);
        move || {
            let text = ChatAction::Send {
                text: "Then run lint",
            };
            chats.act(AGENT, "press-1", text, &PhonePermission::always())
        }
    };
    let (runtime, turn_state) = (backend.runtime.clone(), Arc::clone(&state));
    let (second, heard) = std::sync::mpsc::channel();
    let again = press.clone();
    let meanwhile = move || {
        runtime.block_on(async {
            let rows = vec![
                conversation.message("user-1", AgentTimelineMessageRoleV1::User, "Fix the build"),
                conversation.lifecycle("started-1", AgentTimelineLifecycleStateV1::TurnStarted),
            ];
            conversation.commit(&turn_state, rows).await;
        });
        second.send(again()).unwrap();
    };
    backend
        .before
        .lock()
        .unwrap()
        .push(("agent_conversation.deliver_input", Box::new(meanwhile)));

    let first = tokio::task::spawn_blocking(press).await.unwrap();
    let second = heard.try_recv().expect("the second press went first");
    for (press, sent) in [("first", &first), ("second", &second)] {
        assert_eq!(
            sent.delivery,
            Some(AgentChatDelivery::Steered),
            "{press}: {sent:?}"
        );
    }
    let queue = state.store.read_queued_agent_turns(&session, 0).await;
    let queued = queue.unwrap().inputs.len();
    let (started, steered) = (provider.inputs().len(), provider.steered().len());
    assert_eq!(
        (started, steered, queued),
        (0, 1, 0),
        "the first press heard {first:?}, the second {second:?}"
    );
}

/// An approval that waits is the person's to answer: a message from their
/// phone goes into the running turn, and the approval still waits (#2133).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn a_message_from_the_phone_leaves_a_waiting_approval_alone() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (mut conversation, provider) = chat_coordinator(&state).await;
    let rows = vec![
        conversation.message("user-1", AgentTimelineMessageRoleV1::User, "Fix the build"),
        conversation.lifecycle("started-1", AgentTimelineLifecycleStateV1::TurnStarted),
        conversation.ask("permission-1", AgentPendingRequestKindV1::Permission),
    ];
    conversation.commit(&state, rows).await;
    let (state, phone) = hosted(state).await;

    let sent = send(&phone, "press-1", "Use the other folder").await;
    assert_eq!(sent.delivery, Some(AgentChatDelivery::Steered), "{sent:?}");
    assert_eq!(provider.steered().len(), 1);
    let read = timeline(&phone).await;
    let waiting = read.timeline.expect("a timeline").pending;
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    state.phone_hub.shutdown().await;
}

pub(super) async fn remove(
    phone: &Phone,
    agent_id: &str,
    action_id: &str,
) -> dure_hub_protocol::agent_remove::HubAgentRemoveResult {
    phone
        .ask(HubRequest::RemoveAgentV1 {
            agent_id: agent_id.into(),
            action_id: action_id.into(),
        })
        .await
}

async fn offered_remove(phone: &Phone) -> Vec<bool> {
    let chats = phone.catalog().await.chat_sessions;
    let rows = chats.into_iter();
    rows.map(|chat| chat.presentation.is_some_and(|said| said.removable))
        .collect()
}

/// The removal this backend recorded for the agent.
async fn recorded_removal(state: &ServiceState) -> dure_app::AgentRuntimeRemovalV1 {
    let agent_id = AgentIdV1::new(AGENT).unwrap();
    let close = state.store.effective_agent_runtime_close(&agent_id).await;
    let operation = close.unwrap().expect("a close").intent.operation_id;
    let removal = state.store.agent_runtime_removal(&operation).await;
    removal.unwrap().expect("a removal")
}

/// The list offers it, the press removes it once however often it is sent, and
/// the record names the phone (#3587).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn a_paired_phone_removes_an_agent_once_and_the_record_names_it() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    let (conversation, _provider) = chat_coordinator(&state).await;
    let provider_id = conversation.binding.provider_id.clone();
    let stops = install_runtime(&mut state, provider_id, None);
    let (state, phone) = hosted(state).await;
    assert_eq!(offered_remove(&phone).await, [true]);

    let dm = super::team_personal_files_tests::direct_with(&state, AGENT).await;
    let note = super::team_personal_tests::post(&dm, "Keep this conversation", "kept");
    super::team_personal_tests::command(&state, None, &note)
        .await
        .unwrap();

    // The answer to the first may be lost, so the phone sends the press again.
    for sent in ["first", "again"] {
        let answer = remove(&phone, AGENT, "press-1").await;
        assert!(answer.removed, "{sent}: {answer:?}");
    }
    assert_eq!(stops.load(Ordering::SeqCst), 1);
    assert_eq!(offered_remove(&phone).await, Vec::<bool>::new());

    let recent = super::new_agent_tests::phone_recent(&phone, 50).await;
    assert_eq!(recent[0]["conversation"], json!(dm));
    assert_eq!(recent[0]["with"][0]["here"], false);
    assert!(recent[0].get("failedStart").is_none());
    let removal = recorded_removal(&state).await;
    assert!(removal.completed_at_ms.is_some());
    let requester = removal.requested_by.expect("the phone that asked");
    assert_eq!(
        (
            requester.device_label.as_str(),
            requester.action_id.as_str()
        ),
        ("phone", "press-1")
    );

    // Another press, from a list read before the removal, removes nothing.
    let stale = remove(&phone, AGENT, "press-2").await;
    assert_eq!(
        stale.code,
        Some(dure_hub_protocol::agent_remove::AgentRemoveRefusal::NotRemovable)
    );
    assert_eq!(stops.load(Ordering::SeqCst), 1);
    assert_eq!(recorded_removal(&state).await.requested_by, Some(requester));
    state.phone_hub.shutdown().await;
}

/// What the desktop's Remove runs here is what the phone's runs: once the
/// desktop removed the agent, a phone's old row removes nothing, and the
/// record names no phone.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn a_phone_cannot_remove_what_the_desktop_removed() {
    use dure_hub_protocol::agent_remove::AgentRemoveRefusal;
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    let (conversation, _provider) = chat_coordinator(&state).await;
    let provider_id = conversation.binding.provider_id.clone();
    let stops = install_runtime(&mut state, provider_id, None);
    let (state, phone) = hosted(state).await;

    let body = crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
        schema_version: 1,
        agent_id: AgentIdV1::new(AGENT).unwrap(),
    };
    crate::agent_runtime_remove_apply::apply(&state, "desktop-remove", body)
        .await
        .unwrap();
    let late = remove(&phone, AGENT, "press-1").await;
    assert_eq!(late.code, Some(AgentRemoveRefusal::NotRemovable));
    let unknown = remove(&phone, "nobody", "press-1").await;
    assert_eq!(unknown.code, Some(AgentRemoveRefusal::AgentUnknown));
    assert_eq!(stops.load(Ordering::SeqCst), 1);
    assert_eq!(recorded_removal(&state).await.requested_by, None);
    state.phone_hub.shutdown().await;
}

/// A provider that keeps its process keeps the agent. The same press hears
/// that again without another stop, and a new press may try once more.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn an_agent_that_does_not_stop_stays_and_can_be_removed_later() {
    use dure_hub_protocol::agent_remove::AgentRemoveRefusal;
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    let (conversation, _provider) = chat_coordinator(&state).await;
    let provider_id = conversation.binding.provider_id.clone();
    let busy = structured_provider_runtime::StructuredProviderRuntimeErrorKindV1::SourceBusy;
    let stops = install_runtime(&mut state, provider_id, Some(busy));
    let (state, phone) = hosted(state).await;

    for _ in 0..2 {
        let kept = remove(&phone, AGENT, "press-1").await;
        assert_eq!(kept.code, Some(AgentRemoveRefusal::SourceRetained));
    }
    assert_eq!(stops.load(Ordering::SeqCst), 1);
    assert_eq!(offered_remove(&phone).await, [true]);
    let kept = remove(&phone, AGENT, "press-2").await;
    assert_eq!(kept.code, Some(AgentRemoveRefusal::SourceRetained));
    assert_eq!(stops.load(Ordering::SeqCst), 2);
    state.phone_hub.shutdown().await;
}

/// A Chat agent that rests is listed as one that ended, with since when it
/// rests (#3928). One that a schedule started is left out, so sleeping runs
/// never flood the mobile Work list (#3595). The phone reads both.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn a_resting_chat_agent_is_listed_unless_a_schedule_started_it() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (conversation, _provider) = chat_coordinator(&state).await;
    let agent_id = conversation.binding.agent_id.clone();
    let selection = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let operation_id = OperationIdV1::new("dormant-phone-catalog-1").unwrap();
    let intent = AgentRuntimeTransitionIntentV1 {
        schema_version: 1,
        operation_id: operation_id.clone(),
        idempotency_key: "dormant-phone-catalog-key-1".into(),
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

    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(state.store.database_path())
        .foreign_keys(false);
    let pool = sqlx::SqlitePool::connect_with(options).await.unwrap();
    let (state, phone) = hosted(state).await;
    let listed = phone.catalog().await.chat_sessions;
    assert_eq!(listed.len(), 1);
    let shown = listed[0].presentation.as_ref().unwrap();
    assert_eq!(shown.display_state.as_deref(), Some("exited"));
    assert_eq!(
        shown.resting_since_ms,
        u64::try_from(dormant.updated_at_ms).ok()
    );

    for sql in [
        "INSERT INTO agent_spawn_receipts (operation_id, idempotency_key, plan_token, state, last_sequence, receipt_json, created_at_ms, updated_at_ms) \
         VALUES ('scheduled-run', 'scheduled-key', 'plan', 'succeeded', 1, json_object('plan', json_object('agentId', ?1)), 1, 1)",
        "INSERT INTO schedule_occurrences (idempotency_key, schedule_id, schema_version, schedule_revision, run_template_json, state, operation_id, created_at_ms, updated_at_ms) \
         SELECT 'scheduled-key', 'schedule-1', 2, 1, '{}', 'started', 'scheduled-run', 1, 1 WHERE ?1 <> ''",
    ] {
        sqlx::query(sql)
            .bind(agent_id.as_str())
            .execute(&pool)
            .await
            .unwrap();
    }
    pool.close().await;
    assert_eq!(phone.catalog().await.chat_sessions, []);
    let read = timeline(&phone).await;
    assert!(
        read.timeline.is_some(),
        "dormant chat must stay reachable: {read:?}"
    );
    state.phone_hub.shutdown().await;
}
