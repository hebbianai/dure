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
}

async fn check(child: bool, reply: Reply) {
    let (root, state, _, _) = fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let busy = BusyCoordinator::start(&state).await;
    let binding = busy.coordinator.binding.clone();
    let session = &binding.interaction_session_id;
    let path = root.path().join("late.sock");
    let listener = tokio::net::UnixListener::bind(&path).unwrap();
    let (release, released) = tokio::sync::oneshot::channel();
    let (seen, id) = tokio::sync::oneshot::channel();
    let peer = tokio::spawn(async move {
        let mut socket = tokio_tungstenite::accept_async(listener.accept().await.unwrap().0)
            .await
            .unwrap();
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
                    Reply::Refused => {
                        response =
                            json!({"id":request["id"],"error":{"code":-32600,"message":"refused"}})
                    }
                    Reply::Accepted => {}
                }
                socket
                    .send(Message::Text(response.to_string().into()))
                    .await
                    .unwrap();
                assert!(socket.next().await.is_none(), "a second steer");
                return;
            }
            socket
                .send(Message::Text(response.to_string().into()))
                .await
                .unwrap();
        }
    });
    let (client, incoming) =
        crate::json_rpc_socket_client::JsonRpcSocketClient::connect(&path, Default::default())
            .await
            .unwrap();
    let bridge = Arc::new(
        crate::codex_timeline_bridge::CodexTimelineBridge::new(
            binding.clone(),
            client,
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
    let handler = bridge.spawn(crate::json_rpc_socket_client::HandedOverIncoming {
        early: vec![],
        incoming,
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
                hearing: Hearing::NextStep,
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
    let id = id.await.unwrap();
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
    tokio::time::timeout(HANG_DEADLINE, async {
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
    })
    .await
    .unwrap();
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
