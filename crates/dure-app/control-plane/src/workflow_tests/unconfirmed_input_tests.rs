//! The local command provider takes an input before its acknowledgement is lost.
//! An unconfirmed receipt is not permission to deliver those words again.
use super::*;
use crate::phone_hub::personal_route::{Route, Runtimes, pass};
use crate::workflow_tests::team_personal_tests as personal;

#[tokio::test]
async fn a_lost_acknowledgement_drain_never_queues_or_replays_the_input() {
    let chat = Chat::working().await;
    assert_eq!(chat.conversation.binding.provider_id.as_str(), "codex");
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    chat.person("lost-ack").await;
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    chat.provider
        .lost_acknowledgement
        .store(true, Ordering::SeqCst);
    let binding = &chat.conversation.binding;
    assert!(
        chat.state
            .agent_conversations
            .start_queued_turn(binding)
            .await
            .is_err()
    );
    assert_eq!(chat.provider.heard(), [TEXT]);
    assert!(
        chat.queue().await.is_empty(),
        "a lost acknowledgement must not enqueue a replay"
    );
    let effect = chat
        .state
        .store
        .agent_input_effect(
            &binding.interaction_session_id,
            &AgentClientMessageIdV1::new("lost-ack").unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(effect.state, dure_app::AgentTurnEffectStateV1::Failed);
    assert_eq!(
        effect.provider_receipt.unwrap()["errorCode"],
        "agent_conversation_turn_unconfirmed"
    );
    assert!(
        chat.state
            .agent_conversations
            .start_queued_turn(binding)
            .await
            .unwrap()
            .is_none()
    );
    replace_runtime(&chat.state, binding, chat.provider.clone()).await;
    let recovered = chat.page().await.binding;
    assert!(
        chat.state
            .agent_conversations
            .start_queued_turn(&recovered)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(chat.provider.heard(), [TEXT]);
    // A new send is the person's choice, independent of the uncertain ID.
    chat.provider
        .lost_acknowledgement
        .store(false, Ordering::SeqCst);
    assert_eq!(
        chat.delivered("manual-resend").await,
        went("started", "manual-resend")
    );
    assert_eq!(chat.provider.heard(), [TEXT, TEXT]);
}

#[tokio::test]
async fn work_keeps_the_lost_acknowledgement_visible_even_with_an_old_fallback() {
    let chat = Chat::working().await;
    let binding = &chat.conversation.binding;
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    chat.state
        .phone_hub
        .host(std::sync::Weak::new())
        .await
        .unwrap();
    personal::switch(&chat.state, true).await;
    let notes = personal::notes(&chat.state).await;
    let principal = personal::add(&chat.state, binding.agent_id.as_str(), &notes).await;
    let mut post = personal::post(&notes, TEXT, "work-lost-ack");
    if let dure_team::host::Command::Post { mentions, .. } = &mut post {
        mentions.push(principal.clone());
    }
    personal::command(&chat.state, None, &post).await.unwrap();
    let opened = crate::phone_hub::personal_ops::opened_at_home(&chat.state).await;
    pass(&chat.state, &opened, &mut Route::default(), &Runtimes)
        .await
        .unwrap();
    let queued = chat.queue().await;
    assert_eq!(queued.len(), 1);
    let id = AgentClientMessageIdV1::new(&queued[0]).unwrap();
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    chat.provider
        .lost_acknowledgement
        .store(true, Ordering::SeqCst);
    assert!(
        chat.state
            .agent_conversations
            .start_queued_turn(binding)
            .await
            .is_err()
    );
    for old_fallback in [false, true] {
        if old_fallback {
            // Seed the same extra input that the old backend wrote.
            let effect = chat
                .state
                .store
                .agent_input_effect(&binding.interaction_session_id, &id)
                .await
                .unwrap()
                .unwrap();
            let fallback_id = dure_app::refused_steer_queue_id(id.as_str());
            let fallback = AgentStartTurnIntentV1 {
                client_message_id: AgentClientMessageIdV1::new(&fallback_id).unwrap(),
                turn_id: AgentTurnIdV1::new(&fallback_id).unwrap(),
                ..effect.intent
            };
            chat.state
                .store
                .enqueue_agent_turn(&fallback, None)
                .await
                .unwrap();
        }
        let read = personal::query(&chat.state, None, &personal::latest(&notes))
            .await
            .unwrap();
        assert_eq!(
            read["answer"]["with"]["messages"][0]["notDelivered"][0]["limit"],
            "delivery.unconfirmed",
            "{read}"
        );
        let progress =
            crate::phone_hub::personal_delivery::read_chat_input(&chat.state, binding, id.as_str())
                .await
                .unwrap();
        assert_eq!(progress.effect.unwrap().intent.client_message_id, id);
        assert!(chat.queue().await.is_empty());
    }
    assert_eq!(chat.provider.heard().len(), 1);
    chat.provider
        .lost_acknowledgement
        .store(false, Ordering::SeqCst);
    let mut resend = personal::post(&notes, TEXT, "work-manual-resend");
    if let dure_team::host::Command::Post { mentions, .. } = &mut resend {
        mentions.push(principal);
    }
    personal::command(&chat.state, None, &resend).await.unwrap();
    pass(&chat.state, &opened, &mut Route::default(), &Runtimes)
        .await
        .unwrap();
    assert_eq!(chat.provider.heard().len(), 2);
}

#[tokio::test]
async fn an_unanswered_local_queue_dispatch_reads_as_unconfirmed_after_replacement() {
    use dure_app::AgentQueuedTurnStore as _;
    let chat = Chat::working().await;
    let binding = &chat.conversation.binding;
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    chat.person("interrupted").await;
    chat.state
        .store
        .prepare_queued_agent_steer(
            &binding.interaction_session_id,
            &binding.runtime,
            now_ms().unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
    replace_runtime(&chat.state, binding, chat.provider.clone()).await;
    assert_eq!(
        chat.delivered_twice("interrupted").await,
        went("unconfirmed", "interrupted")
    );
    assert!(chat.provider.heard().is_empty());
    assert!(chat.queue().await.is_empty());
}
