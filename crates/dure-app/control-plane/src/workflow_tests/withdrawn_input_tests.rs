//! A delete after the turn claimed its input (#4937).
use super::*;
use crate::agent_conversation::continuation;
use crate::agent_inbox::{InboxMessageIds, withdraw_all};
use dure_app::AgentTurnEffectStateV1;

async fn withdraw(chat: &Chat, input: &str) {
    let ids = InboxMessageIds {
        interaction_id: format!("message.{input}"),
        input_id: input.into(),
    };
    withdraw_all(&chat.state, &chat.conversation.binding.agent_id, &ids)
        .await
        .unwrap();
}

// Let the first Work message start a fresh turn and the rest join it.
async fn holding(names: &[&str]) -> (Listed, Vec<u64>, Vec<String>) {
    let mut listed = Listed::working().await;
    let mut seqs = Vec::new();
    for name in names {
        listed.write_words(name, name).await;
        seqs.push(listed.newest().await);
    }
    let chat = &mut listed.chat;
    let inputs = chat.queue().await;
    assert_eq!(inputs.len(), names.len());
    let end = chat
        .conversation
        .lifecycle("done", AgentTimelineLifecycleStateV1::TurnCompleted);
    chat.conversation.commit(&chat.state, vec![end]).await;
    chat.provider.lacks_steering.store(false, Ordering::SeqCst);
    for id in &inputs {
        let taken = chat
            .state
            .agent_conversations
            .start_queued_turn(&chat.conversation.binding)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(taken.intent.client_message_id.as_str(), id);
    }
    assert!(chat.queue().await.is_empty());
    (listed, seqs, inputs)
}

async fn cut(chat: &mut Chat, exited: bool) {
    if exited {
        let exit = chat
            .conversation
            .session_ended("killed", json!({"code": null, "signal": "SIGKILL"}));
        chat.conversation.commit(&chat.state, vec![exit]).await;
    }
    // The cut notice is only due for a recent replacement.
    let mut source = chat.conversation.binding.clone();
    source.updated_at_ms = now_ms().unwrap();
    replace_runtime(&chat.state, &source, chat.provider.clone()).await;
}

async fn advance(chat: &Chat) {
    continuation::advance(&chat.state, &chat.conversation.binding.agent_id, None)
        .await
        .unwrap();
}

#[tokio::test]
async fn unread_survivors_wait_in_order_after_two_deletes_and_a_restart() {
    let (mut listed, seqs, ids) = holding(&["first", "keep", "gone", "last"]).await;
    listed.delete(seqs[0]).await;
    listed.delete(seqs[2]).await;
    let chat = &mut listed.chat;
    withdraw(chat, &ids[0]).await;
    let db = chat._root.path().join("domain.sqlite");
    let reopened = reopen_goal_runtime_fixture(&chat.state, &db).await;
    chat.state = Arc::new(reopened);
    chat.state
        .agent_conversation_runtimes
        .register(chat.conversation.binding.clone(), chat.provider.clone())
        .unwrap();
    cut(chat, true).await;
    assert_eq!(
        chat.queue().await,
        [1, 3].map(|i| dure_app::refused_steer_queue_id(&ids[i]))
    );
}

#[tokio::test]
async fn the_cut_notice_gives_only_the_surviving_words_in_order() {
    let (mut listed, seqs, ids) = holding(&["first", "second", "third"]).await;
    let heard = listed.chat.provider.heard();
    listed.delete(seqs[0]).await;
    let chat = &mut listed.chat;
    cut(chat, false).await;
    advance(chat).await;
    assert_eq!(
        chat.queue().await,
        [dure_app::refused_steer_queue_id(&ids[1])]
    );
    advance(chat).await;
    assert_eq!(
        chat.provider.heard().last().unwrap(),
        &dure_app::cut_notice_with_messages(&heard[1..])
    );
}

#[tokio::test]
async fn deleting_the_only_input_leaves_no_copy_or_notice() {
    for exited in [true, false] {
        let (mut listed, seqs, _) = holding(&["alone"]).await;
        listed.delete(seqs[0]).await;
        cut(&mut listed.chat, exited).await;
        assert!(listed.chat.queue().await.is_empty());
        advance(&listed.chat).await;
        assert!(listed.chat.queue().await.is_empty());
        assert_eq!(listed.chat.provider.heard().len(), 1);
        assert_eq!(listed.says().await, [false, false, true]);
    }
}

#[tokio::test]
async fn a_delete_after_the_return_leaves_only_the_other_message() {
    for exited in [true, false] {
        let (mut listed, seqs, ids) = holding(&["stay", "gone"]).await;
        cut(&mut listed.chat, exited).await;
        if !exited {
            advance(&listed.chat).await;
        }
        assert!(!listed.chat.queue().await.is_empty());
        listed.delete(seqs[1]).await;
        let chat = &listed.chat;
        assert_eq!(
            chat.queue().await,
            [dure_app::refused_steer_queue_id(&ids[0])]
        );
        let heard = chat.provider.heard();
        let id = AgentClientMessageIdV1::new(dure_app::refused_steer_queue_id(&ids[0])).unwrap();
        let kept = chat
            .state
            .store
            .inspect_agent_input(&chat.conversation.binding.interaction_session_id, &id)
            .await
            .unwrap()
            .unwrap();
        if exited {
            assert_eq!(kept.intent().input, heard[0]);
        } else {
            assert_eq!(
                kept.intent().input,
                dure_app::cut_notice_with_messages(&heard[..1])
            );
            advance(chat).await;
            let delivered = chat.provider.heard();
            assert_eq!(delivered.len(), 3);
            assert_eq!(delivered[2], kept.intent().input);
        }
    }
}

#[tokio::test]
async fn deleting_a_shared_notices_opener_twice_keeps_the_other_message() {
    let (mut listed, seqs, ids) = holding(&["opener", "next"]).await;
    cut(&mut listed.chat, false).await;
    let chat = &listed.chat;
    advance(chat).await;
    listed.delete(seqs[0]).await;
    withdraw(chat, &ids[0]).await;
    let key = dure_app::refused_steer_queue_id(&ids[0]);
    assert_eq!(chat.queue().await, std::slice::from_ref(&key));
    let id = AgentClientMessageIdV1::new(key).unwrap();
    let kept = chat
        .state
        .store
        .inspect_agent_input(&chat.conversation.binding.interaction_session_id, &id)
        .await
        .unwrap()
        .unwrap();
    let heard = chat.provider.heard();
    assert_eq!(
        kept.intent().input,
        dure_app::cut_notice_with_messages(&heard[1..])
    );
    listed.delete(seqs[1]).await;
    assert!(chat.queue().await.is_empty());
    advance(chat).await;
    assert!(chat.queue().await.is_empty());
    assert_eq!(chat.provider.heard(), heard);
    assert_eq!(listed.says().await, [false, false, true]);
}

#[tokio::test]
async fn a_read_input_keeps_its_accepted_receipt() {
    let (mut listed, seqs, ids) = holding(&["answered"]).await;
    let chat = &mut listed.chat;
    let session = chat.conversation.binding.interaction_session_id.clone();
    let id = AgentClientMessageIdV1::new(&ids[0]).unwrap();
    let before = chat
        .state
        .store
        .agent_input_effect(&session, &id)
        .await
        .unwrap();
    assert_eq!(
        before.as_ref().unwrap().state,
        AgentTurnEffectStateV1::Accepted
    );
    let mut reply =
        chat.conversation
            .message("answer", AgentTimelineMessageRoleV1::Assistant, "Done");
    if let dure_app::AgentTimelineMutationV1::Append { item } = &mut reply {
        item.turn_id = Some(before.as_ref().unwrap().intent.turn_id.clone());
        item.client_message_id = Some(id.clone());
    }
    chat.conversation.commit(&chat.state, vec![reply]).await;
    listed.delete(seqs[0]).await;
    cut(&mut listed.chat, true).await;
    assert!(listed.chat.queue().await.is_empty());
    let after = listed.chat.state.store.agent_input_effect(&session, &id);
    assert_eq!(after.await.unwrap(), before);
}

#[tokio::test]
async fn a_refused_claim_does_not_return_a_deleted_steer() {
    let listed = Listed::working().await;
    listed.write("gone").await;
    let gone = listed.newest().await;
    listed.write("stay").await;
    let chat = &listed.chat;
    let binding = &chat.conversation.binding;
    let ids = chat.queue().await;
    let store = &chat.state.store;
    let claim = store
        .prepare_queued_agent_steer(
            &binding.interaction_session_id,
            &binding.runtime,
            now_ms().unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(claim.intent.client_message_id.as_str(), ids[0]);
    listed.delete(gone).await;
    store
        .complete_agent_turn_effect(&dure_app::AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id.clone(),
            runtime: binding.runtime.clone(),
            client_message_id: claim.intent.client_message_id,
            state: AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(json!({"errorCode": "turn_not_running"})),
            updated_at_ms: now_ms().unwrap(),
        })
        .await
        .unwrap();
    assert_eq!(chat.queue().await, ids[1..]);
}

#[tokio::test]
async fn the_api_cannot_queue_a_refused_edit_after_its_message_was_deleted() {
    use crate::agent_conversation_api::InputState;
    let chat = Chat::working().await;
    let api = &chat.state.agent_conversations;
    let edit = format!("{}1", dure_app::edited_input_prefix("original"));
    let intent = chat.intent(&edit, TEXT);
    *chat.provider.refusal.lock().unwrap() = Some("turn_not_running");
    let refused = api.steer_input(&intent, None).await.unwrap();
    assert_eq!(refused, InputState::SteerRefused);
    withdraw(&chat, "original").await;
    let route = dure_app::AgentQueuedInputRouteV1::Sent;
    let held = api
        .queue_unsteered(&intent, refused, None, route)
        .await
        .unwrap();
    assert_eq!(held.state, InputState::Canceled);
    assert!(chat.queue().await.is_empty());
}
