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
