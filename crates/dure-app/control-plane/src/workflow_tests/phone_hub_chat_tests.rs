//! The backend's phone hub lists and drives this backend's own chat agents,
//! with no desktop app to name them (#1246).
use super::child_result_delivery_tests::chat_coordinator;
use super::*;
use crate::phone_hub::test_support::{Phone, relay, turn_on};
use dure_app::{AgentQueuedTurnStore as _, AgentTimelineMessageRoleV1};
use dure_hub_protocol::agent_chat::{
    AgentChatActionState, AgentChatDelivery, AgentChatItem, AgentChatRefusal,
    HubAgentChatActionResult, HubAgentChatTimelineResult, HubAgentChatWatchEvent,
};
use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::watch::WatchSignal;
use dure_phone_hub::host::THIS_BOX_ID;
use dure_phone_hub::test_phone;

const AGENT: &str = "chat-coordinator";

async fn timeline(phone: &Phone) -> HubAgentChatTimelineResult {
    phone
        .ask(HubRequest::AgentChatTimelineV1 {
            box_id: THIS_BOX_ID.into(),
            agent_id: AGENT.into(),
            before: None,
            limit: None,
        })
        .await
}

async fn send(phone: &Phone, action_id: &str, text: &str) -> HubAgentChatActionResult {
    phone
        .ask(HubRequest::AgentChatSendV1 {
            box_id: THIS_BOX_ID.into(),
            agent_id: AGENT.into(),
            action_id: action_id.into(),
            text: text.into(),
        })
        .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_lists_reads_watches_and_messages_a_chat_agent_with_no_app() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (mut conversation, provider) = chat_coordinator(&state).await;
    state.phone_hub.host().await.unwrap();
    turn_on(&state.phone_hub, &relay()).await;
    let phone = Phone::pair(&state.phone_hub).await;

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

/// An agent whose provider ended keeps its place: the message waits in its
/// conversation, which is what makes the backend start the provider again.
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_agent_whose_provider_ended_is_still_listed_and_keeps_the_message() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (conversation, provider) = chat_coordinator(&state).await;
    state.phone_hub.host().await.unwrap();
    turn_on(&state.phone_hub, &relay()).await;
    let phone = Phone::pair(&state.phone_hub).await;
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

async fn next_signal(
    signals: std::sync::mpsc::Receiver<WatchSignal>,
) -> (std::sync::mpsc::Receiver<WatchSignal>, WatchSignal) {
    tokio::task::spawn_blocking(move || {
        let signal = signals
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the watch tells the phone");
        (signals, signal)
    })
    .await
    .unwrap()
}
