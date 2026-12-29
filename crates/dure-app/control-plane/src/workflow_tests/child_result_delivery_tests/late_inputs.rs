use super::*;
use crate::agent_conversation::AgentConversationService;
use crate::agent_inbox::{Handed, Hearing, InboxMessage, InboxMessageIds, input_intent};
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message;

#[derive(Clone, Copy)]
enum Reply {
    Accepted,
    Refused,
    Disconnected,
    Stopped,
    Work,
    Queued,
    EndFirst,
    DeadlineFirst,
}

async fn check(child: bool, reply: Reply) {
    let (root, state, _, _) = fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let busy = BusyCoordinator::start(&state).await;
    let binding = busy.coordinator.binding.clone();
    let session = &binding.interaction_session_id;
    let path = crate::fixture_stream::endpoint(root.path(), "late.sock");
    let listener = dure_backend_client::local_stream::LocalListener::bind(&path).unwrap();
    let (release, released) = tokio::sync::oneshot::channel();
    let (seen, id) = tokio::sync::oneshot::channel();
    let completed = json!({"method":"turn/completed","params":{
        "threadId":binding.provider_conversation_ref,
        "turn":{"id":"running","status":"completed","items":[]}
    }});
    let ended = matches!(reply, Reply::EndFirst | Reply::DeadlineFirst);
    let (settled, after_settlement) = tokio::sync::oneshot::channel();
    let store = state.store.clone();
    let target = binding.clone();
    let accept = tokio::spawn(async move {
        tokio_tungstenite::accept_async(crate::fixture_stream::accepted(&listener).await)
            .await
            .unwrap()
    });
    let (client, incoming) = crate::timeline_bridge_test_support::JsonRpcSocketClient::connect(
        &path,
        Default::default(),
    )
    .await
    .unwrap();
    let mut socket = accept.await.unwrap();
    let bridge = Arc::new(
        crate::timeline_bridge_test_support::CodexTimelineBridge::new(
            binding.clone(),
            client.clone(),
            binding.provider_conversation_ref.clone().unwrap(),
            root.path().into(),
            None,
            crate::provider_turn_settings::ProviderTurnSettings::new(
                ProviderPermissionModeV1::Default,
                None,
                None,
            ),
            Arc::new(AgentConversationService::new(state.store.clone())),
        )
        .await
        .unwrap(),
    );
    let handler = bridge.spawn(crate::timeline_bridge_test_support::HandedOverIncoming {
        early: vec![],
        incoming,
    });
    let observed = Arc::clone(&bridge);
    let peer = tokio::spawn(async move {
        for method in ["turn/start", "turn/steer"] {
            let request: Value =
                serde_json::from_str(socket.next().await.unwrap().unwrap().to_text().unwrap())
                    .unwrap();
            assert_eq!(request["method"], method);
            let mut response = json!({"id":request["id"],"result":{"turn":{"id":"running"}}});
            if method == "turn/steer" {
                seen.send(
                    AgentClientMessageIdV1::new(
                        request["params"]["clientUserMessageId"].as_str().unwrap(),
                    )
                    .unwrap(),
                )
                .unwrap();
                let end = Message::Text(completed.to_string().into());
                if matches!(reply, Reply::EndFirst | Reply::Queued) {
                    socket.send(end.clone()).await.unwrap();
                    while observed.activity().await.working {
                        tokio::task::yield_now().await;
                    }
                    assert!(
                        crate::agent_conversation_outcome::read_tail(&store, &target, 1)
                            .await
                            .unwrap()
                            .unwrap()
                            .active_turn
                            .is_none()
                    );
                    let id = AgentClientMessageIdV1::new(
                        request["params"]["clientUserMessageId"].as_str().unwrap(),
                    )
                    .unwrap();
                    assert_eq!(
                        store
                            .agent_input_effect(&target.interaction_session_id, &id)
                            .await
                            .unwrap()
                            .unwrap()
                            .state,
                        AgentTurnEffectStateV1::Prepared
                    );
                    assert!(
                        store
                            .read_queued_agent_turns(&target.interaction_session_id, 0)
                            .await
                            .unwrap()
                            .inputs
                            .is_empty()
                    );
                }
                tokio::time::pause();
                tokio::time::advance(Duration::from_secs(31)).await;
                tokio::time::resume();
                released.await.unwrap();
                match reply {
                    Reply::Disconnected => return,
                    Reply::Stopped => {
                        let stop: Value = serde_json::from_str(
                            socket.next().await.unwrap().unwrap().to_text().unwrap(),
                        )
                        .unwrap();
                        assert_eq!(stop["method"], "turn/interrupt");
                        response = json!({"id":stop["id"],"result":{}});
                    }
                    Reply::EndFirst | Reply::DeadlineFirst => {
                        if matches!(reply, Reply::DeadlineFirst) {
                            socket.send(end).await.unwrap();
                        }
                        after_settlement.await.unwrap();
                    }
                    Reply::Refused | Reply::Work => {
                        response =
                            json!({"id":request["id"],"error":{"code":-32600,"message":"refused"}})
                    }
                    Reply::Accepted | Reply::Queued => {}
                }
                socket
                    .send(Message::Text(response.to_string().into()))
                    .await
                    .unwrap();
                if ended {
                    let next: Value = serde_json::from_str(
                        socket.next().await.unwrap().unwrap().to_text().unwrap(),
                    )
                    .unwrap();
                    assert_eq!(next["method"], "after");
                    let ack = json!({"id":next["id"],"result":true});
                    socket
                        .send(Message::Text(ack.to_string().into()))
                        .await
                        .unwrap();
                }
                assert!(socket.next().await.is_none(), "a second steer");
                return;
            }
            socket
                .send(Message::Text(response.to_string().into()))
                .await
                .unwrap();
        }
    });

    let active = crate::agent_conversation_outcome::read_tail(&state.store, &binding, 1)
        .await
        .unwrap()
        .unwrap()
        .active_turn
        .unwrap();
    let mut intent = input_intent(
        &binding,
        active.client_message_id.to_string(),
        "Start".into(),
    )
    .unwrap();
    intent.turn_id = active.turn_id;
    bridge.start_turn(&binding, &intent).await.unwrap();
    state
        .agent_conversation_runtimes
        .register(binding.clone(), bridge)
        .unwrap();
    if matches!(reply, Reply::Queued) {
        let input = input_intent(&binding, "queued".into(), "A message".into()).unwrap();
        state
            .agent_conversations
            .queue_input(
                &input,
                dure_app::AgentQueuedInputRouteV1::Backend(None),
                None,
            )
            .await
            .unwrap();
        let drain = state.agent_conversations.start_queued_turn(&binding).await;
        assert_eq!(
            drain.unwrap().unwrap().state,
            AgentTurnEffectStateV1::Uncertain
        );
        let id = id.await.unwrap();
        release.send(()).unwrap();
        let effect = || state.store.agent_input_effect(session, &id);
        eventually(async || {
            effect().await.unwrap().unwrap().state != AgentTurnEffectStateV1::Prepared
        })
        .await
        .unwrap();
        assert_eq!(
            effect().await.unwrap().unwrap().state,
            AgentTurnEffectStateV1::Accepted
        );
        assert!(busy.queue(&state).await.is_empty());
        peer.abort();
        handler.abort();
        return;
    }
    let heard = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = heard.clone();
    state
        .agent_conversations
        .service()
        .on_accepted_input(move |_| {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        });
    let hand = || {
        AgentInbox::Conversation(binding.clone()).hand(
            &state,
            InboxMessage {
                ids: InboxMessageIds {
                    interaction_id: "inbox-1".into(),
                    input_id: "msg-1".into(),
                },
                title: "Message".into(),
                markdown: "A message".into(),
                from: None,
                hearing: if matches!(reply, Reply::Work) {
                    Hearing::PersonsTurn
                } else {
                    Hearing::NextStep
                },
                chat_notice: None,
            },
        )
    };
    let notices = || state.store.child_result_notices(session);
    let mut deliveries = ChildResultDeliveries::new(&state);
    if child {
        report_child(
            &state,
            &busy.authority,
            "ready",
            "waiting",
            ("none", None),
            "1",
        );
    }
    if matches!(reply, Reply::Work) {
        hand().await.unwrap();
        let id = id.await.unwrap();
        let read =
            || crate::phone_hub::personal_delivery::read_chat_input(&state, &binding, id.as_str());
        assert_eq!(
            read().await.unwrap().effect.unwrap().state,
            AgentTurnEffectStateV1::Prepared
        );
        release.send(()).unwrap();
        eventually(async || {
            state
                .store
                .agent_input_effect(session, &id)
                .await
                .unwrap()
                .unwrap()
                .state
                == AgentTurnEffectStateV1::Failed
        })
        .await
        .unwrap();
        assert!(
            matches!(read().await.unwrap().input, Some(AgentInputReceiptV1::Queued { receipt })
                if receipt.state == AgentQueuedTurnStateV1::Queued)
        );
        assert_eq!(busy.queue(&state).await.len(), 1);
        hand().await.unwrap();
        assert_eq!(busy.queue(&state).await.len(), 1);
        handler.abort();
        peer.abort();
        return;
    }
    if matches!(reply, Reply::EndFirst) {
        assert_eq!(hand().await.unwrap(), Handed::Waits);
        assert_eq!(busy.queue(&state).await.len(), 1);
    } else {
        for _ in 0..2 {
            if child {
                child_result_delivery::tick(&state, &mut deliveries)
                    .await
                    .unwrap();
                let parts = notices().await.unwrap();
                assert!(parts[0].heard.is_none());
                assert!(parts[0].pending.is_some());
            } else {
                assert_eq!(hand().await.unwrap_err().code, "agent_inbox_silent");
            }
            assert!(busy.queue(&state).await.is_empty());
        }
    }
    let id = id.await.unwrap();
    if matches!(reply, Reply::EndFirst) {
        assert_eq!(
            state
                .store
                .agent_input_effect(session, &id)
                .await
                .unwrap()
                .unwrap()
                .state,
            AgentTurnEffectStateV1::Failed
        );
    }
    release.send(()).unwrap();
    if matches!(reply, Reply::Stopped) {
        let stop = json!(dure_app::AgentInterruptTurnRequestV1 {
            schema_version: 1,
            interaction_session_id: session.clone(),
            runtime: binding.runtime.clone(),
            turn_id: intent.turn_id,
            client_message_id: intent.client_message_id,
            interrupt_request_id: "stop".into(),
            requested_at_ms: now_ms().unwrap(),
        });
        state
            .agent_conversations
            .dispatch(
                crate::agent_conversation_api::INTERRUPT_TURN_OPERATION,
                &stop,
            )
            .await
            .unwrap()
            .unwrap();
    }
    let taken = matches!(reply, Reply::Accepted);
    tokio::time::timeout(
        if ended {
            Duration::from_secs(4)
        } else {
            HANG_DEADLINE
        },
        async {
            loop {
                if let Some(AgentInputReceiptV1::Turn { receipt }) =
                    state.store.inspect_agent_input(session, &id).await.unwrap()
                    && receipt.state
                        == if taken {
                            AgentTurnEffectStateV1::Accepted
                        } else {
                            AgentTurnEffectStateV1::Failed
                        }
                    && (taken || !busy.queue(&state).await.is_empty())
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        },
    )
    .await
    .unwrap();
    if ended {
        settled.send(()).unwrap();
        // A subsequent round trip proves the late acceptance was consumed.
        assert_eq!(client.request("after", json!({})).await.unwrap(), true);
        assert_eq!(
            state
                .store
                .agent_input_effect(session, &id)
                .await
                .unwrap()
                .unwrap()
                .state,
            AgentTurnEffectStateV1::Failed
        );
    }
    for _ in 0..2 {
        if child {
            child_result_delivery::tick(&state, &mut deliveries)
                .await
                .unwrap();
            let parts = notices().await.unwrap();
            assert_eq!(parts[0].heard.is_some(), taken);
            assert_eq!(parts[0].pending.is_some(), !taken);
        } else {
            assert_eq!(
                hand().await.unwrap(),
                if taken { Handed::Taken } else { Handed::Waits }
            );
        }
        assert_eq!(busy.queue(&state).await.len(), usize::from(!taken));
    }
    // An acceptance counts once, also when it comes after the sender left.
    let heard = || heard.load(std::sync::atomic::Ordering::SeqCst);
    if taken {
        eventually(async || heard() > 0).await.unwrap();
    }
    assert_eq!(heard(), usize::from(taken));
    if matches!(reply, Reply::Disconnected) {
        peer.await.unwrap()
    } else {
        assert!(!peer.is_finished());
        peer.abort();
    }
    handler.abort();
}

#[tokio::test]
async fn child_result_late_acceptance() {
    check(true, Reply::Accepted).await;
}

#[tokio::test]
async fn child_result_late_refusal() {
    check(true, Reply::Refused).await;
}

#[tokio::test]
async fn child_result_disconnect() {
    check(true, Reply::Disconnected).await;
}

#[tokio::test]
async fn inbox_late_acceptance() {
    check(false, Reply::Accepted).await;
}

#[tokio::test]
async fn inbox_late_refusal() {
    check(false, Reply::Refused).await;
}

#[tokio::test]
async fn inbox_disconnect() {
    check(false, Reply::Disconnected).await;
}

#[tokio::test]
async fn inbox_stop_while_steering() {
    check(false, Reply::Stopped).await;
}

#[tokio::test]
async fn child_result_stop_while_steering() {
    check(true, Reply::Stopped).await;
}

#[tokio::test]
async fn late_work_steer_refusal_waits_once() {
    check(false, Reply::Work).await;
}

#[tokio::test]
async fn late_background_steer_after_turn_end() {
    check(false, Reply::EndFirst).await;
}

#[tokio::test]
async fn late_background_steer_before_turn_end() {
    check(false, Reply::DeadlineFirst).await;
}

#[tokio::test]
async fn queued_backend_steer_keeps_its_reply_even_after_turn_end() {
    check(false, Reply::Queued).await;
}

async fn codex_bridge_on_socket(
    root: &std::path::Path,
    state: &ServiceState,
    binding: &dure_app::AgentInteractionBindingV1,
    socket_name: &str,
) -> (
    Arc<crate::timeline_bridge_test_support::CodexTimelineBridge<crate::SqliteDomainStore>>,
    tokio_tungstenite::WebSocketStream<dure_backend_client::local_stream::LocalStream>,
    tokio::task::JoinHandle<()>,
) {
    let path = crate::fixture_stream::endpoint(root, socket_name);
    let listener = dure_backend_client::local_stream::LocalListener::bind(&path).unwrap();
    let accept = tokio::spawn(async move {
        tokio_tungstenite::accept_async(crate::fixture_stream::accepted(&listener).await)
            .await
            .unwrap()
    });
    let (client, incoming) = crate::timeline_bridge_test_support::JsonRpcSocketClient::connect(
        &path,
        Default::default(),
    )
    .await
    .unwrap();
    let socket = accept.await.unwrap();
    let bridge = Arc::new(
        crate::timeline_bridge_test_support::CodexTimelineBridge::new(
            binding.clone(),
            client,
            binding.provider_conversation_ref.clone().unwrap(),
            root.into(),
            None,
            crate::provider_turn_settings::ProviderTurnSettings::new(
                ProviderPermissionModeV1::Default,
                None,
                None,
            ),
            Arc::new(AgentConversationService::new(state.store.clone())),
        )
        .await
        .unwrap(),
    );
    let handler = bridge.spawn(crate::timeline_bridge_test_support::HandedOverIncoming {
        early: vec![],
        incoming,
    });
    (bridge, socket, handler)
}

#[tokio::test]
async fn codex_unanswered_inbox_start_waits_for_replacement_runtime_through_queue_loop() {
    for arrived_in_history in [false, true] {
        let (root, state, _, _) =
            fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
        let (chat, _) = chat_agent_of(
            &state,
            "codex",
            "chat-codex",
            "Chat Codex",
            "thread-1",
            "interaction-codex",
        )
        .await;
        let binding = chat.binding;
        let session = &binding.interaction_session_id;
        let (bridge1, mut socket1, handler1) =
            codex_bridge_on_socket(root.path(), &state, &binding, "codex-1.sock").await;
        state
            .agent_conversation_runtimes
            .register(binding.clone(), bridge1)
            .unwrap();

        assert_eq!(
            AgentInbox::Conversation(binding.clone())
                .hand(
                    &state,
                    InboxMessage {
                        ids: InboxMessageIds {
                            interaction_id: "inbox-1".into(),
                            input_id: "msg-1".into(),
                        },
                        title: "Message".into(),
                        markdown: "A message".into(),
                        from: None,
                        hearing: Hearing::NextStep,
                        chat_notice: None,
                    },
                )
                .await
                .unwrap(),
            Handed::Waits
        );

        let peer1 = tokio::spawn(async move {
            let frame = socket1.next().await.unwrap().unwrap();
            let request: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            assert_eq!(request["method"], "turn/start");
            let client_message_id = request["params"]["clientUserMessageId"]
                .as_str()
                .unwrap()
                .to_owned();
            let text = request["params"]["input"][0]["text"]
                .as_str()
                .unwrap()
                .to_owned();
            drop(socket1);
            (client_message_id, text)
        });

        let first =
            crate::agent_conversation::continuation::advance(&state, &binding.agent_id, None).await;
        assert!(first.is_err());
        let (first_id, first_input) = peer1.await.unwrap();

        // The queue loop runs again before the dead runtime leaves the registry.
        assert!(state.agent_conversation_runtimes.resolve(&binding).is_ok());
        assert!(
            crate::agent_conversation::continuation::advance(&state, &binding.agent_id, None)
                .await
                .unwrap()
                .is_none()
        );
        let queued = state
            .store
            .read_queued_agent_turns(session, 0)
            .await
            .unwrap();
        assert_eq!(queued.inputs.len(), 1);
        assert_eq!(
            queued.inputs[0].client_message_id.as_str(),
            format!("{first_id}-queued")
        );
        assert!(matches!(
            state
                .store
                .inspect_agent_input(session, &queued.inputs[0].client_message_id)
                .await
                .unwrap(),
            Some(AgentInputReceiptV1::Queued { receipt })
                if receipt.state == AgentQueuedTurnStateV1::Queued
        ));
        assert!(state.stable_runtime_requests.has_pending(&binding.agent_id));

        // The replacement runtime reconciles thread history and attaches.
        handler1.abort();
        state
            .agent_conversation_runtimes
            .retire(session, &binding.runtime)
            .unwrap();
        let (bridge2, mut socket2, handler2) =
            codex_bridge_on_socket(root.path(), &state, &binding, "codex-2.sock").await;
        let turns = if arrived_in_history {
            vec![json!({
                "id": "provider-turn-1",
                "status": "completed",
                "startedAt": 1000,
                "completedAt": 1001,
                "items": [{
                    "type": "userMessage",
                    "id": "user-1",
                    "clientId": first_id,
                    "content": [{"type": "text", "text": first_input}],
                }],
            })]
        } else {
            vec![]
        };
        bridge2
            .reconcile_history(
                json!({
                    "thread": {
                        "id": binding.provider_conversation_ref,
                        "turns": turns,
                    }
                }),
                0,
            )
            .await
            .unwrap();
        state
            .agent_conversation_runtimes
            .register_attached(state.agent_conversations.service(), &binding, bridge2)
            .await
            .unwrap();

        let peer2 = tokio::spawn(async move {
            let mut starts = Vec::new();
            while let Some(Ok(frame)) = socket2.next().await {
                if !frame.is_text() {
                    continue;
                }
                let request: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
                if request["method"] == "turn/start" {
                    starts.push(
                        request["params"]["input"][0]["text"]
                            .as_str()
                            .unwrap()
                            .to_owned(),
                    );
                    let response = json!({
                        "id": request["id"],
                        "result": { "turn": { "id": "provider-turn-2" } }
                    });
                    socket2
                        .send(Message::Text(response.to_string().into()))
                        .await
                        .unwrap();
                }
            }
            starts
        });

        for _ in 0..2 {
            crate::agent_conversation::continuation::advance(&state, &binding.agent_id, None)
                .await
                .unwrap();
        }
        assert!(
            state
                .store
                .read_queued_agent_turns(session, 0)
                .await
                .unwrap()
                .inputs
                .is_empty()
        );

        state
            .agent_conversation_runtimes
            .retire(session, &binding.runtime)
            .unwrap();
        handler2.abort();
        let starts = tokio::time::timeout(HANG_DEADLINE, peer2)
            .await
            .unwrap()
            .unwrap();
        if arrived_in_history {
            assert!(starts.is_empty(), "first copy arrived: {starts:?}");
        } else {
            assert_eq!(starts.len(), 1, "expected one retry: {starts:?}");
            assert!(starts[0].starts_with(dure_app::POSSIBLE_DUPLICATE_NOTE_V1));
            assert!(starts[0].contains("A message"));
        }
    }
}

#[tokio::test]
async fn claude_unanswered_inbox_start_waits_for_replacement_runtime_through_queue_loop() {
    use crate::claude_sdk_host_client::ClaudeDch1QueryIdentity;
    use crate::claude_timeline_bridge::ClaudeTimelineBridge;
    use crate::timeline_bridge_test_support::{encode_frame, host_client, read_frame};
    use tokio::io::AsyncWriteExt;

    for arrived_in_history in [false, true] {
        let (_root, state, _, _) =
            fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
        let (chat, _) = chat_agent_of(
            &state,
            "claude",
            "chat-claude",
            "Chat Claude",
            "claude-session-1",
            "interaction-claude",
        )
        .await;
        let binding = chat.binding;
        let session = &binding.interaction_session_id;
        let identity = ClaudeDch1QueryIdentity {
            runtime_generation: binding.runtime.runtime_generation.clone(),
            query_epoch: binding.runtime.provider_epoch.clone(),
            relay_id: "relay-1".into(),
        };
        let (stream1, peer1) = crate::fixture_stream::pair().await;
        let (client1, _events1, _terminal1) = host_client(stream1, "host-1");
        let bridge1 = Arc::new(
            ClaudeTimelineBridge::new(
                Arc::new(AgentConversationService::new(state.store.clone())),
                client1,
                session.clone(),
                identity.clone(),
            )
            .unwrap(),
        );
        state
            .agent_conversation_runtimes
            .register(binding.clone(), bridge1)
            .unwrap();

        assert_eq!(
            AgentInbox::Conversation(binding.clone())
                .hand(
                    &state,
                    InboxMessage {
                        ids: InboxMessageIds {
                            interaction_id: "inbox-1".into(),
                            input_id: "msg-1".into(),
                        },
                        title: "Message".into(),
                        markdown: "A message".into(),
                        from: None,
                        hearing: Hearing::NextStep,
                        chat_notice: None,
                    },
                )
                .await
                .unwrap(),
            Handed::Waits
        );

        let peer1_task = tokio::spawn(async move {
            let (mut reader1, _writer1) = peer1.into_split();
            let request = read_frame(&mut reader1).await.unwrap();
            assert_eq!(request["action"], "start_turn");
            let client_message_id = request["payload"]["turn"]["clientMessageId"]
                .as_str()
                .unwrap()
                .to_owned();
            drop((reader1, _writer1));
            client_message_id
        });

        let first =
            crate::agent_conversation::continuation::advance(&state, &binding.agent_id, None).await;
        assert!(first.is_err());
        let first_id = peer1_task.await.unwrap();

        // The queue loop runs again before the dead runtime leaves the registry.
        assert!(state.agent_conversation_runtimes.resolve(&binding).is_ok());
        assert!(
            crate::agent_conversation::continuation::advance(&state, &binding.agent_id, None)
                .await
                .unwrap()
                .is_none()
        );
        let queued = state
            .store
            .read_queued_agent_turns(session, 0)
            .await
            .unwrap();
        assert_eq!(queued.inputs.len(), 1);
        assert_eq!(
            queued.inputs[0].client_message_id.as_str(),
            format!("{first_id}-queued")
        );
        assert!(matches!(
            state
                .store
                .inspect_agent_input(session, &queued.inputs[0].client_message_id)
                .await
                .unwrap(),
            Some(AgentInputReceiptV1::Queued { receipt })
                if receipt.state == AgentQueuedTurnStateV1::Queued
        ));
        assert!(state.stable_runtime_requests.has_pending(&binding.agent_id));

        // The replacement runtime reconciles host replay and attaches.
        state
            .agent_conversation_runtimes
            .retire(session, &binding.runtime)
            .unwrap();
        let (stream2, peer2) = crate::fixture_stream::pair().await;
        let (client2, _events2, _terminal2) = host_client(stream2, "host-2");
        let bridge2 = Arc::new(
            ClaudeTimelineBridge::new(
                Arc::new(AgentConversationService::new(state.store.clone())),
                client2,
                session.clone(),
                identity.clone(),
            )
            .unwrap(),
        );
        bridge2
            .validate_attached_snapshot(&json!({
                "queries": [{ "identity": identity, "state": "waiting_for_input" }]
            }))
            .unwrap();

        let peer2_task = tokio::spawn(async move {
            let (mut reader, mut writer) = peer2.into_split();
            let mut starts = Vec::new();
            let mut sequence = 0_u64;
            while let Ok(request) = read_frame(&mut reader).await {
                sequence += 1;
                let action = request["action"].as_str().unwrap();
                let result = match action {
                    "history_page" => json!({
                        "status": "complete",
                        "offset": 0,
                        "nextOffset": 0,
                        "hasMore": false,
                        "items": [],
                    }),
                    "ack_history" | "ack" => json!({}),
                    "replay" => {
                        let after = request["payload"]["afterSequence"].as_i64().unwrap();
                        if arrived_in_history && after == 0 {
                            json!({
                                "events": [
                                    {
                                        "sequence": 1,
                                        "kind": "user_message_accepted",
                                        "payload": { "clientMessageId": first_id },
                                    },
                                    {
                                        "sequence": 2,
                                        "kind": "turn_completed",
                                        "payload": { "clientMessageId": first_id },
                                    },
                                ],
                                "latestSequence": 2,
                                "hasMore": false,
                            })
                        } else {
                            json!({
                                "events": [],
                                "latestSequence": after,
                                "hasMore": false,
                            })
                        }
                    }
                    "pending_snapshot" => json!({
                        "observedThroughSequence": if arrived_in_history { 2 } else { 0 },
                        "requests": [],
                    }),
                    "start_turn" => {
                        starts.push(
                            request["payload"]["turn"]["input"]
                                .as_str()
                                .unwrap()
                                .to_owned(),
                        );
                        json!({})
                    }
                    other => panic!("unexpected Claude host action: {other}"),
                };
                writer
                    .write_all(
                        &encode_frame(json!({
                            "hostGeneration": "host-2",
                            "kind": "response",
                            "ok": true,
                            "requestSequence": request["requestSequence"],
                            "serverSequence": sequence,
                            "result": result,
                        }))
                        .unwrap(),
                    )
                    .await
                    .unwrap();
            }
            starts
        });

        bridge2.reconcile().await.unwrap();
        state
            .agent_conversation_runtimes
            .register_attached(state.agent_conversations.service(), &binding, bridge2)
            .await
            .unwrap();

        for _ in 0..2 {
            crate::agent_conversation::continuation::advance(&state, &binding.agent_id, None)
                .await
                .unwrap();
        }
        assert!(
            state
                .store
                .read_queued_agent_turns(session, 0)
                .await
                .unwrap()
                .inputs
                .is_empty()
        );

        state
            .agent_conversation_runtimes
            .retire(session, &binding.runtime)
            .unwrap();
        let starts = tokio::time::timeout(HANG_DEADLINE, peer2_task)
            .await
            .unwrap()
            .unwrap();
        if arrived_in_history {
            assert!(starts.is_empty(), "first copy arrived: {starts:?}");
        } else {
            assert_eq!(starts.len(), 1, "expected one retry: {starts:?}");
            assert!(starts[0].starts_with(dure_app::POSSIBLE_DUPLICATE_NOTE_V1));
            assert!(starts[0].contains("A message"));
        }
    }
}
