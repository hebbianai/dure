use super::*;
use crate::agent_inbox::{AgentInbox, Hearing, InboxMessage, InboxMessageIds};
use dure_app::{AgentNoticeKindV1, AgentTimelineItemBodyV1, AgentTurnEffectStateV1};

async fn send(chat: &Chat, remote: bool) {
    let sender = dure_app::AgentIdV1::new("agent-remote-1").unwrap();
    AgentInbox::Conversation(chat.conversation.binding.clone())
        .deliver(
            &chat.state,
            InboxMessage {
                ids: InboxMessageIds {
                    interaction_id: "inbox-agent-1".into(),
                    input_id: "inbox-agent-1".into(),
                },
                title: "Agent message".into(),
                markdown: "yes".into(),
                from: remote.then(|| {
                    agent_orchestration::domain::InteractionSender::remote(
                        crate::client_link::remote_sender(
                            "build-box",
                            &dure_app::ClientOutboxSenderV1::of(sender, "builder"),
                        ),
                    )
                }),
                hearing: Hearing::OwnTurn,
                chat_notice: remote,
            },
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn another_agents_words_join_the_turn_once_and_never_answer_its_request() {
    for remote in [false, true] {
        for kind in [
            AgentPendingRequestKindV1::Permission,
            AgentPendingRequestKindV1::Question,
        ] {
            let mut chat = Chat::working().await;
            let ask = chat.conversation.ask("request-1", kind);
            chat.conversation.commit(&chat.state, vec![ask]).await;
            let turn = chat.page().await.active_turn.unwrap().turn_id;
            for _ in 0..2 {
                send(&chat, remote).await;
                assert_eq!(chat.waiting().await, ["request-1"]);
                assert_eq!(chat.provider.heard(), ["yes"]);
                assert!(chat.queue().await.is_empty());
            }
            let page = chat.page().await;
            let rows: Vec<_> = page
                .rows
                .iter()
                .filter(|row| {
                    row.item
                        .client_message_id
                        .as_ref()
                        .is_some_and(|id| id.as_str() == "inbox-agent-1")
                })
                .collect();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].item.turn_id.as_ref(), Some(&turn));
            if remote {
                assert!(matches!(&rows[0].item.body,
                    AgentTimelineItemBodyV1::Notice { notice, markdown }
                    if notice.kind == AgentNoticeKindV1::RemoteMessage && markdown == "yes"));
            } else {
                assert!(matches!(&rows[0].item.body,
                    AgentTimelineItemBodyV1::Message { role: AgentTimelineMessageRoleV1::User, markdown }
                    if markdown == "yes"));
            }
        }
    }
}

#[tokio::test]
async fn refused_remote_steer_keeps_one_visible_input_and_its_sender_for_the_next_turn() {
    let mut chat = Chat::working().await;
    *chat.provider.refusal.lock().unwrap() = Some("turn_not_running");
    for _ in 0..2 {
        send(&chat, true).await;
        assert_eq!(chat.queue().await, ["inbox-agent-1-queued"]);
    }
    let page = chat.page().await;
    assert!(chat.provider.heard().is_empty());
    assert!(
        !page
            .rows
            .iter()
            .any(|row| matches!(row.item.body, AgentTimelineItemBodyV1::Notice { .. }))
    );
    let notice = page.queued_inputs.inputs[0].notice.clone().unwrap();
    assert_eq!(notice.kind, AgentNoticeKindV1::RemoteMessage);
    assert_eq!(
        notice
            .sender
            .as_ref()
            .unwrap()
            .remote
            .as_ref()
            .unwrap()
            .profile_id,
        "build-box"
    );
    let effect = chat
        .state
        .store
        .agent_input_effect(
            &chat.conversation.binding.interaction_session_id,
            &AgentClientMessageIdV1::new("inbox-agent-1").unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(effect.state, AgentTurnEffectStateV1::Failed);

    let finished = chat
        .conversation
        .lifecycle("finished", AgentTimelineLifecycleStateV1::TurnCompleted);
    chat.conversation.commit(&chat.state, vec![finished]).await;
    *chat.provider.refusal.lock().unwrap() = None;
    let taken = chat
        .state
        .agent_conversations
        .start_queued_turn(&chat.conversation.binding)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        taken.intent.client_message_id.as_str(),
        "inbox-agent-1-queued"
    );
    assert_eq!(taken.state, AgentTurnEffectStateV1::Accepted);
    assert_eq!(chat.provider.heard(), ["yes"]);
    let page = chat.page().await;
    assert!(page.queued_inputs.inputs.is_empty());
    let notices: Vec<_> = page
        .rows
        .iter()
        .filter(|row| matches!(row.item.body, AgentTimelineItemBodyV1::Notice { .. }))
        .collect();
    assert_eq!(notices.len(), 1);
    assert_eq!(
        notices[0].item.body,
        AgentTimelineItemBodyV1::Notice {
            notice,
            markdown: "yes".into()
        }
    );
}

#[tokio::test]
async fn an_agent_message_queued_during_attach_loss_joins_the_recovered_turn_once() {
    for remote in [false, true] {
        let chat = Chat::working().await;
        let binding = &chat.conversation.binding;
        let turn = chat.page().await.active_turn.unwrap().turn_id;
        assert!(
            chat.state
                .agent_conversation_runtimes
                .retire(&binding.interaction_session_id, &binding.runtime)
                .unwrap()
        );
        send(&chat, remote).await;
        assert_eq!(chat.queue().await, ["inbox-agent-1"]);
        assert!(
            chat.state
                .agent_conversations
                .start_queued_turn(binding)
                .await
                .is_err()
        );
        assert!(chat.provider.heard().is_empty());

        chat.state
            .agent_conversation_runtimes
            .register(binding.clone(), chat.provider.clone())
            .unwrap();
        let taken = chat
            .state
            .agent_conversations
            .start_queued_turn(binding)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(taken.intent.turn_id, turn);
        assert_eq!(taken.state, AgentTurnEffectStateV1::Accepted);
        assert!(
            chat.state
                .agent_conversations
                .start_queued_turn(binding)
                .await
                .unwrap()
                .is_none()
        );
        send(&chat, remote).await;
        assert_eq!(chat.provider.heard(), ["yes"]);
        assert!(chat.queue().await.is_empty());
        let page = chat.page().await;
        let inputs: Vec<_> = page
            .rows
            .iter()
            .filter(|row| {
                row.item
                    .client_message_id
                    .as_ref()
                    .is_some_and(|id| id.as_str() == "inbox-agent-1")
                    && row.item.body.is_turn_input()
            })
            .collect();
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].item.turn_id.as_ref(), Some(&turn));
        if remote {
            assert!(
                matches!(&inputs[0].item.body, AgentTimelineItemBodyV1::Notice { notice, .. }
                if notice.kind == AgentNoticeKindV1::RemoteMessage)
            );
        }
    }
}
