use super::*;
use crate::agent_inbox::{AgentInbox, Hearing, InboxMessage, InboxMessageIds};
use dure_app::{AgentNoticeKindV1, AgentTimelineItemBodyV1, AgentTurnEffectStateV1};

async fn send(chat: &Chat, remote: bool) {
    let sender = dure_app::AgentIdV1::new("agent-remote-1").unwrap();
    let from = remote.then(|| {
        agent_orchestration::domain::InteractionSender::remote(crate::client_link::remote_sender(
            "build-box",
            &dure_app::ClientOutboxSenderV1::of(sender, "builder"),
        ))
    });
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
                chat_notice: from.as_ref().and_then(crate::agent_inbox::remote_notice),
                from,
                hearing: Hearing::OwnTurn,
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

#[tokio::test]
async fn non_person_inbox_messages_queue_instead_of_steering_into_a_person_turn() {
    for remote in [false, true] {
        let mut chat = Chat::working().await;
        let binding = chat.conversation.binding.clone();
        let active_turn = chat.page().await.active_turn.unwrap().turn_id;

        // A person's Work message steers into the running turn and marks it as
        // carrying person input.
        AgentInbox::Conversation(binding.clone())
            .deliver(
                &chat.state,
                InboxMessage {
                    ids: InboxMessageIds {
                        interaction_id: "person-msg-1".into(),
                        input_id: "person-msg-1".into(),
                    },
                    title: "Person message".into(),
                    markdown: "first owner question".into(),
                    chat_notice: None,
                    from: None,
                    hearing: Hearing::PersonsTurn,
                },
            )
            .await
            .unwrap();
        assert_eq!(chat.provider.heard(), ["first owner question"]);
        assert!(chat.queue().await.is_empty());

        // Another agent's inbox message, from here or relayed from another
        // computer, yields to the person's active turn and queues cleanly
        // under its original ID without recording a refused steer.
        send(&chat, remote).await;
        assert_eq!(chat.provider.heard(), ["first owner question"]);
        assert_eq!(chat.queue().await, ["inbox-agent-1"]);
        assert!(
            chat.state
                .store
                .agent_input_effect(
                    &binding.interaction_session_id,
                    &AgentClientMessageIdV1::new("inbox-agent-1").unwrap(),
                )
                .await
                .unwrap()
                .is_none(),
            "yielding to a person turn must not record a refused steer effect"
        );

        // Even an explicit queue drain while the person turn is running leaves
        // the background message queued.
        assert!(
            chat.state
                .agent_conversations
                .start_queued_turn(&binding)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(chat.queue().await, ["inbox-agent-1"]);

        // Another follow-up from the person still steers into the active turn.
        AgentInbox::Conversation(binding.clone())
            .deliver(
                &chat.state,
                InboxMessage {
                    ids: InboxMessageIds {
                        interaction_id: "person-msg-2".into(),
                        input_id: "person-msg-2".into(),
                    },
                    title: "Person follow-up".into(),
                    markdown: "second owner question".into(),
                    chat_notice: None,
                    from: None,
                    hearing: Hearing::PersonsTurn,
                },
            )
            .await
            .unwrap();
        assert_eq!(
            chat.provider.heard(),
            ["first owner question", "second owner question"]
        );

        // Once the person turn completes, the queued background message starts
        // the next turn cleanly with its notice intact.
        let finished = chat
            .conversation
            .lifecycle("finished", AgentTimelineLifecycleStateV1::TurnCompleted);
        chat.conversation.commit(&chat.state, vec![finished]).await;
        let next = chat
            .state
            .agent_conversations
            .start_queued_turn(&binding)
            .await
            .unwrap()
            .expect("queued background message should start the next turn");
        assert_eq!(next.intent.client_message_id.as_str(), "inbox-agent-1");
        assert_ne!(next.intent.turn_id, active_turn);
        assert_eq!(next.state, AgentTurnEffectStateV1::Accepted);
        assert_eq!(
            chat.provider.heard(),
            ["first owner question", "second owner question", "yes"]
        );
        assert!(chat.queue().await.is_empty());
        if remote {
            let page = chat.page().await;
            assert!(page.rows.iter().any(|row| {
                row.item
                    .client_message_id
                    .as_ref()
                    .is_some_and(|id| id.as_str() == "inbox-agent-1")
                    && matches!(
                        &row.item.body,
                        AgentTimelineItemBodyV1::Notice { notice, markdown }
                            if notice.kind == AgentNoticeKindV1::RemoteMessage && markdown == "yes"
                    )
            }));
        }
    }
}

/// The person's words, steered into the running turn, which then carries them.
async fn person_joins(chat: &Chat) {
    let person = Some(AgentInputOriginV1::Person);
    let intent = chat.intent("person-1", "first owner question");
    let conversations = &chat.state.agent_conversations;
    let steered = conversations.steer_input(&intent, person).await.unwrap();
    assert_eq!(steered, crate::agent_conversation_api::InputState::Taken);
}

/// An agent's `dure send` joins the person's turn whatever of the backend's
/// own waits for the next one (#4189).
#[tokio::test]
async fn sends_join_a_person_turn_past_a_waiting_inbox_message() {
    let mut chat = Chat::working().await;
    let binding = chat.conversation.binding.clone();
    person_joins(&chat).await;
    send(&chat, false).await;
    assert_eq!(chat.queue().await, ["inbox-agent-1"]);
    for id in ["send-1", "send-2"] {
        assert_eq!(chat.delivered_twice(id).await, went("steered", id));
    }
    assert_eq!(chat.provider.heard(), ["first owner question", TEXT, TEXT]);
    assert_eq!(chat.queue().await, ["inbox-agent-1"]);

    let finished = chat
        .conversation
        .lifecycle("finished", AgentTimelineLifecycleStateV1::TurnCompleted);
    chat.conversation.commit(&chat.state, vec![finished]).await;
    let next = chat
        .state
        .agent_conversations
        .start_queued_turn(&binding)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(next.intent.client_message_id.as_str(), "inbox-agent-1");
    assert!(chat.queue().await.is_empty());
}

/// A send that waited is heard before the ones sent after it, also in the
/// person's turn (#4189).
#[tokio::test]
async fn a_later_send_never_passes_one_that_still_waits_in_a_person_turn() {
    let chat = Chat::working().await;
    let binding = chat.conversation.binding.clone();
    person_joins(&chat).await;
    send(&chat, false).await;
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    chat.expect_queued("send-1", "one", None).await;
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    chat.expect_queued("send-2", "two", None).await;
    assert_eq!(chat.provider.heard(), ["first owner question"]);
    for _ in 0..2 {
        chat.state
            .agent_conversations
            .start_queued_turn(&binding)
            .await
            .unwrap()
            .unwrap();
    }
    assert_eq!(
        chat.provider.heard(),
        ["first owner question", "one", "two"]
    );
    assert_eq!(chat.queue().await, ["inbox-agent-1"]);
}

#[tokio::test]
async fn continuation_schedules_a_refused_steer_and_retries_when_the_pause_elapses() {
    use crate::agent_conversation::continuation::advance;
    let chat = Chat::working().await;
    let binding = &chat.conversation.binding;
    let session = &binding.interaction_session_id;
    let turn = chat.page().await.active_turn.unwrap().turn_id;
    *chat.provider.refusal.lock().unwrap() = Some("turn_not_running");
    send(&chat, true).await;
    let id = AgentClientMessageIdV1::new("inbox-agent-1").unwrap();
    let refused = chat
        .state
        .store
        .agent_input_effect(session, &id)
        .await
        .unwrap()
        .unwrap();
    *chat.provider.refusal.lock().unwrap() = None;
    assert_eq!(
        advance(&chat.state, &binding.agent_id, None).await.unwrap(),
        Some(refused.updated_at_ms + 60_000)
    );
    assert!(chat.provider.heard().is_empty());
    // Queue eligibility uses wall time. Age the durable refusal as it would
    // look to a restarted continuation after one minute without a push.
    let db = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(chat.state.store.database_path()),
    )
    .await
    .unwrap();
    sqlx::query(
        "UPDATE agent_turn_effects SET updated_at_ms = updated_at_ms - 60000 \
        WHERE interaction_session_id = ?1 AND client_message_id = ?2",
    )
    .bind(session.as_str())
    .bind(id.as_str())
    .execute(&db)
    .await
    .unwrap();
    advance(&chat.state, &binding.agent_id, None).await.unwrap();
    assert_eq!(chat.provider.heard(), ["yes"]);
    assert!(chat.queue().await.is_empty());
    assert_eq!(chat.page().await.active_turn.unwrap().turn_id, turn);
}

#[tokio::test]
async fn continuation_keeps_refused_steer_wake_when_a_later_queued_message_succeeds() {
    use crate::agent_conversation::continuation::advance;
    use dure_app::AgentQueuedTurnStore;
    let chat = Chat::working().await;
    let binding = &chat.conversation.binding;
    let session = &binding.interaction_session_id;
    *chat.provider.refusal.lock().unwrap() = Some("turn_not_running");
    send(&chat, true).await;
    let first_id = AgentClientMessageIdV1::new("inbox-agent-1").unwrap();
    let refused = chat
        .state
        .store
        .agent_input_effect(session, &first_id)
        .await
        .unwrap()
        .unwrap();
    *chat.provider.refusal.lock().unwrap() = None;

    // A second queued message arrives while the first is cooling down.
    let second = chat.intent("inbox-agent-2", "second message");
    chat.state
        .store
        .queue_agent_input(
            &second,
            None,
            dure_app::AgentQueuedInputRouteV1::Backend(None),
        )
        .await
        .unwrap();

    // Delivering the second message must preserve the retry wake for the first.
    assert_eq!(
        advance(&chat.state, &binding.agent_id, None).await.unwrap(),
        Some(refused.updated_at_ms + 60_000)
    );
    assert_eq!(chat.provider.heard(), ["second message"]);
    assert_eq!(chat.queue().await, ["inbox-agent-1-queued"]);
}
