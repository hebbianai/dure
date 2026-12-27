use super::*;
use crate::phone_hub::personal_route::{Route, Runtimes, pass};
use crate::workflow_tests::team_personal_tests as personal;

#[tokio::test]
async fn work_keeps_its_delivery_notice_when_a_drain_is_unconfirmed_after_recovery() {
    for working in [false, true] {
        let chat = if working {
            Chat::working().await
        } else {
            Chat::idle().await
        };
        let binding = &chat.conversation.binding;
        chat.state
            .agent_conversation_runtimes
            .retire(&binding.interaction_session_id, &binding.runtime)
            .unwrap();
        chat.state
            .phone_hub
            .host(std::sync::Weak::new())
            .await
            .unwrap();
        personal::switch(&chat.state, true).await;
        let notes = personal::notes(&chat.state).await;
        let principal = personal::add(&chat.state, binding.agent_id.as_str(), &notes).await;
        let mut post = personal::post(&notes, TEXT, "work-unconfirmed");
        if let dure_team::host::Command::Post { mentions, .. } = &mut post {
            mentions.push(principal);
        }
        personal::command(&chat.state, None, &post).await.unwrap();
        let opened = crate::phone_hub::personal_ops::opened_at_home(&chat.state).await;
        pass(&chat.state, &opened, &mut Route::default(), &Runtimes)
            .await
            .unwrap();
        let read = personal::query(&chat.state, None, &personal::latest(&notes))
            .await
            .unwrap();
        assert_eq!(
            read["answer"]["with"]["messages"][0]["notDelivered"][0]["limit"],
            if working {
                "agent.step"
            } else {
                "delivery.waiting"
            },
            "{read}"
        );

        // The backend records the claim, then stops before calling the provider.
        let prepared = if working {
            chat.state
                .store
                .prepare_queued_agent_steer(
                    &binding.interaction_session_id,
                    &binding.runtime,
                    now_ms().unwrap(),
                )
                .await
                .unwrap()
                .unwrap()
        } else {
            chat.state
                .store
                .prepare_queued_agent_turn(
                    &binding.interaction_session_id,
                    &binding.runtime,
                    now_ms().unwrap(),
                )
                .await
                .unwrap()
                .unwrap()
        };
        // Reattach after forcing the message through the queue.
        chat.state
            .agent_conversation_runtimes
            .register(binding.clone(), chat.provider.clone())
            .unwrap();
        personal::check_prepared_wait(
            &chat.state,
            binding,
            &prepared.intent.client_message_id,
            async || {
                personal::query(&chat.state, None, &personal::latest(&notes))
                    .await
                    .unwrap()["answer"]["with"]["messages"][0]["notDelivered"][0]["limit"]
                    .clone()
            },
        )
        .await;
        // Work must not offer Send again while the provider may still reply.
        let open = personal::query(&chat.state, None, &personal::latest(&notes))
            .await
            .unwrap();
        assert_eq!(
            open["answer"]["with"]["messages"][0]["notDelivered"][0]["limit"], "delivery.waiting",
            "{open}"
        );
        // The process can exit before the registry retires its commands.
        let mut conversation = ChatConversation {
            binding: binding.clone(),
            sequence: chat.conversation.sequence,
        };
        let exit = conversation.row(
            "exit",
            dure_app::AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::SessionExited,
                detail: Some(r#"{"code":1,"signal":null}"#.into()),
            },
        );
        conversation.commit(&chat.state, vec![exit]).await;
        let exited = personal::query(&chat.state, None, &personal::latest(&notes))
            .await
            .unwrap();
        assert_eq!(
            exited["answer"]["with"]["messages"][0]["notDelivered"][0]["limit"],
            "delivery.unconfirmed",
            "{exited}"
        );
        replace_runtime(&chat.state, binding, chat.provider.clone()).await;
        let read = personal::query(&chat.state, None, &personal::latest(&notes))
            .await
            .unwrap();
        assert_eq!(
            read["answer"]["with"]["messages"][0]["notDelivered"][0]["limit"],
            "delivery.unconfirmed",
            "{read}"
        );
        let effect = chat
            .state
            .store
            .agent_input_effect(
                &binding.interaction_session_id,
                &prepared.intent.client_message_id,
            )
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            effect.state,
            dure_app::AgentTurnEffectStateV1::Prepared
                | dure_app::AgentTurnEffectStateV1::Uncertain
        ));
        assert!(chat.provider.heard().is_empty());
        assert!(chat.queue().await.is_empty());
        // Nobody knows whether the provider has it: that is no proof.
        assert_eq!(
            chat.state
                .store
                .agent_input_taken(&binding.agent_id, &prepared.intent.client_message_id)
                .await
                .unwrap(),
            Some(false)
        );
    }
}

async fn chat_with_work_queue() -> Chat {
    let chat = Chat::working().await;
    let binding = &chat.conversation.binding;
    chat.state
        .agent_conversation_runtimes
        .retire(&binding.interaction_session_id, &binding.runtime)
        .unwrap();
    chat.state
        .phone_hub
        .host(std::sync::Weak::new())
        .await
        .unwrap();
    personal::switch(&chat.state, true).await;
    chat
}

/// The person took the message back from the queue and discarded it: the Work
/// conversation stops saying that it waits.
#[tokio::test]
async fn an_edited_queued_message_that_is_discarded_no_longer_waits_in_work() {
    let chat = chat_with_work_queue().await;
    let binding = &chat.conversation.binding;
    let notes = personal::notes(&chat.state).await;
    let principal = personal::add(&chat.state, binding.agent_id.as_str(), &notes).await;
    let mut post = personal::post(&notes, TEXT, "work-discarded");
    if let dure_team::host::Command::Post { mentions, .. } = &mut post {
        mentions.push(principal);
    }
    personal::command(&chat.state, None, &post).await.unwrap();
    let opened = crate::phone_hub::personal_ops::opened_at_home(&chat.state).await;
    pass(&chat.state, &opened, &mut Route::default(), &Runtimes)
        .await
        .unwrap();
    let message = || async {
        personal::query(&chat.state, None, &personal::latest(&notes))
            .await
            .unwrap()["answer"]["with"]["messages"][0]
            .clone()
    };
    assert_eq!(message().await["notDelivered"][0]["limit"], "agent.step");

    let queue = chat.queue().await;
    assert_eq!(queue.len(), 1);
    chat.state
        .agent_conversations
        .cancel_queued(&AgentCancelQueuedTurnV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id.clone(),
            client_message_id: AgentClientMessageIdV1::new(queue[0].as_str()).unwrap(),
            notice_revision: None,
        })
        .await
        .unwrap();
    let message = message().await;
    assert_eq!(message["body"], TEXT);
    assert!(message["notDelivered"].get(0).is_none(), "{message}");
}

#[tokio::test]
async fn work_lists_a_wait_until_the_last_queued_direct_message_is_withdrawn() {
    let chat = chat_with_work_queue().await;
    let binding = &chat.conversation.binding;
    let direct = personal::request(
        &chat.state,
        "team.personal_open",
        json!({ "schemaVersion": 1, "agentId": binding.agent_id }),
    )
    .await
    .unwrap();
    let dm = serde_json::from_value(direct["conversation"].clone()).unwrap();
    let opened = crate::phone_hub::personal_ops::opened_at_home(&chat.state).await;
    let recent = || async {
        let query = dure_team::host::Query::Recent {
            kinds: vec![dure_team::conversation::ConversationKind::Dm],
            after: None,
            limit: 10,
        };
        personal::query(&chat.state, None, &query).await.unwrap()["answer"]["with"]["items"][0]
            .clone()
    };
    for id in ["first", "second"] {
        personal::command(&chat.state, None, &personal::post(&dm, TEXT, id))
            .await
            .unwrap();
        pass(&chat.state, &opened, &mut Route::default(), &Runtimes)
            .await
            .unwrap();
    }
    let queue = chat.queue().await;
    assert_eq!(queue.len(), 2);
    let before = recent().await;
    assert_eq!(before["newest"]["text"], TEXT);
    use crate::agent_conversation_api::{
        CANCEL_QUEUED_TURN_OPERATION, DELIVER_INPUT_OPERATION, ReadForm,
    };
    let change = async |operation: &str, body: Value| {
        let mut updates = chat.state.phone_hub.personal_progress.changes();
        let mut wake = Box::pin(crate::phone_hub::personal_delivery::changed(
            &chat.state,
            &mut updates,
        ));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), wake.as_mut())
                .await
                .is_err()
        );
        let result = crate::child_result_notices::serve(
            &chat.state,
            operation,
            &body,
            ReadForm::V10,
            Some(dure_app::AgentInputOriginV1::Person),
        )
        .await
        .unwrap()
        .unwrap();
        tokio::time::timeout(std::time::Duration::from_millis(500), wake)
            .await
            .unwrap()
            .unwrap();
        result
    };
    let watched = personal::watch(&chat.state, None).await;
    for id in queue.iter().rev() {
        let waits = recent().await;
        assert!(waits.get("messagesWithdrawn").is_none());
        assert!(waits.get("messagesReceived").is_none());
        change(
            CANCEL_QUEUED_TURN_OPERATION,
            json!({
                "schemaVersion": 1,
                "interactionSessionId": binding.interaction_session_id,
                "clientMessageId": id,
            }),
        )
        .await;
    }
    // Another window was between watches during both cancellations.
    let resumed = personal::watch(&chat.state, Some(&watched["cursor"])).await;
    assert_eq!(resumed["gap"], true, "{resumed}");
    let after = recent().await;
    assert_eq!(after["messagesWithdrawn"], true, "{after}");
    assert!(after.get("messagesReceived").is_none(), "{after}");
    let lookup = dure_team::host::Query::DirectWith {
        agent_id: dure_team::id::AgentRef::new(binding.agent_id.as_str()).unwrap(),
    };
    let found = personal::query(&chat.state, None, &lookup).await.unwrap();
    assert_eq!(found["answer"]["with"]["items"], json!([after]));
    assert_eq!(after["newest"], before["newest"]);

    // A separate Chat input is unrelated. Sending an edit puts the
    // original Work message back in play under the edited input's ID.
    chat.state
        .agent_conversation_runtimes
        .register(binding.clone(), chat.provider.clone())
        .unwrap();
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    chat.person("another-input").await;
    assert_eq!(recent().await["messagesWithdrawn"], true);
    let edit = format!("{}-edited-1", queue[1]);
    let result = change(DELIVER_INPUT_OPERATION, chat.body(&edit, TEXT)).await;
    assert_eq!(result["delivery"], "queued");
    let edited = recent().await;
    assert!(edited.get("messagesWithdrawn").is_none());
    assert!(edited.get("messagesReceived").is_none());
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    for _ in 0..2 {
        chat.state
            .agent_conversations
            .start_queued_turn(binding)
            .await
            .unwrap()
            .unwrap();
    }
    assert!(chat.queue().await.is_empty());
    // The agent has the edited one, and the other was taken back.
    let received = recent().await;
    assert!(received.get("messagesWithdrawn").is_none());
    assert_eq!(received["messagesReceived"], true, "{received}");

    // It still has it once it runs no more. A later message waits.
    chat.state
        .agent_conversation_runtimes
        .retire(&binding.interaction_session_id, &binding.runtime)
        .unwrap();
    assert_eq!(recent().await["messagesReceived"], true);
    personal::command(&chat.state, None, &personal::post(&dm, TEXT, "third"))
        .await
        .unwrap();
    let waits = recent().await;
    assert!(waits.get("messagesReceived").is_none(), "{waits}");
}

#[tokio::test]
async fn work_keeps_its_delivery_notice_while_a_chat_stops_without_a_reply() {
    let chat = chat_with_work_queue().await;
    let binding = &chat.conversation.binding;
    let state = &chat.state;
    let notes = personal::notes(state).await;
    let principal = personal::add(state, binding.agent_id.as_str(), &notes).await;
    let mut post = personal::post(&notes, TEXT, "abandoned");
    if let dure_team::host::Command::Post { mentions, .. } = &mut post {
        mentions.push(principal);
    }
    personal::command(state, None, &post).await.unwrap();
    let opened = crate::phone_hub::personal_ops::opened_at_home(state).await;
    pass(state, &opened, &mut Route::default(), &Runtimes)
        .await
        .unwrap();
    state
        .store
        .prepare_queued_agent_steer(
            &binding.interaction_session_id,
            &binding.runtime,
            now_ms().unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
    state
        .store
        .admit_agent_runtime_close(&AgentRuntimeCloseIntentV1 {
            schema_version: AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1,
            operation_id: OperationIdV1::new("close-chat").unwrap(),
            idempotency_key: "close-chat".into(),
            source: state
                .store
                .agent_runtime_selection(&binding.agent_id)
                .await
                .unwrap()
                .unwrap(),
            source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                binding: binding.clone(),
            },
            stopped_transition: None,
            requested_at_ms: now_ms().unwrap(),
        })
        .await
        .unwrap();
    let reason = async || {
        personal::query(state, None, &personal::latest(&notes))
            .await
            .unwrap()["answer"]["with"]["messages"][0]["notDelivered"][0]["limit"]
            .clone()
    };
    // Until the stopping Chat is closed, its reply can still arrive.
    let runtimes = &state.agent_conversation_runtimes;
    runtimes
        .register(binding.clone(), chat.provider.clone())
        .unwrap();
    let open = reason().await;
    assert!(
        runtimes
            .retire(&binding.interaction_session_id, &binding.runtime)
            .unwrap()
    );
    let changing = reason().await;
    crate::workflow_tests::agent_stake_tests::finish_stop(state, &binding.agent_id).await;
    assert_eq!(
        [open, changing, reason().await],
        [
            json!("delivery.waiting"),
            json!("delivery.unconfirmed"),
            json!("delivery.unconfirmed")
        ]
    );
}
