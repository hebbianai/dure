//! A schedule's prompt in the conversation of an agent that exists (#3508):
//! it takes a turn of its own, at most one waits, and its occurrence says
//! what became of it.
use super::*;
use crate::schedule_runtime::{self, ScheduleForm};
use dure_app::{ScheduleLaunchStateV1, ScheduleOccurrenceRecordV2};

const PROMPT: &str = "How is it going?";

/// Saves a schedule that is due every minute for the chat's agent, as a
/// client that knows such schedules does.
async fn check_in(chat: &Chat) {
    let body = json!({
        "schemaVersion": 1, "scheduleId": "check-in", "expectedRevision": 0,
        "idempotencyKey": "check-in-create", "name": "Check-in", "enabled": true,
        "expression": "* * * * *", "timezone": "UTC",
        "agentPrompt": { "agentId": chat.conversation.binding.agent_id, "prompt": PROMPT },
    });
    let knows = ScheduleForm::of(&["schedule.agent_target_v1".to_owned()]);
    schedule_runtime::invoke(&chat.state, knows, "schedule.put", &body)
        .await
        .unwrap();
}

/// Every occurrence, the oldest first.
async fn occurrences(chat: &Chat) -> Vec<ScheduleOccurrenceRecordV2> {
    let store = &chat.state.store;
    let mut all = store.schedule_occurrences(None, 10).await.unwrap();
    all.reverse();
    all
}

/// The prompt is never sent on top of a running turn: it waits in the
/// conversation's queue. While it waits, a later occurrence leaves no second
/// prompt beside it and says it was merged. Once a turn took the prompt, its
/// occurrence is over under the prompt's ID, and the next one sends anew.
#[tokio::test]
async fn a_prompt_waits_for_a_turn_of_its_own_and_later_ones_are_merged_into_it() {
    let mut chat = Chat::working().await;
    check_in(&chat).await;

    schedule_runtime::tick(&chat.state, 120_000).await.unwrap();
    assert!(
        chat.provider.heard().is_empty(),
        "not into the running turn"
    );
    // The next tick of its minute claims the occurrence again, and leaves
    // it waiting.
    schedule_runtime::tick(&chat.state, 150_000).await.unwrap();
    let queued = chat.queue().await;
    assert_eq!(queued.len(), 1);
    let waiting = occurrences(&chat).await;
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert_eq!(waiting[0].launch_state, ScheduleLaunchStateV1::Pending);
    assert_eq!(
        waiting[0].agent_id.as_ref(),
        Some(&chat.conversation.binding.agent_id)
    );

    schedule_runtime::tick(&chat.state, 180_000).await.unwrap();
    assert_eq!(chat.queue().await, queued, "one prompt waits");
    let both = occurrences(&chat).await;
    assert_eq!(both.len(), 2, "{both:?}");
    assert_eq!(both[0].launch_state, ScheduleLaunchStateV1::Pending);
    assert_eq!(
        both[1].error_code.as_deref(),
        Some("schedule_prompt_merged")
    );

    let finished = chat
        .conversation
        .lifecycle("finished", AgentTimelineLifecycleStateV1::TurnCompleted);
    chat.conversation.commit(&chat.state, vec![finished]).await;
    let conversations = &chat.state.agent_conversations;
    let started = conversations.start_queued_turn(&chat.conversation.binding);
    started.await.unwrap().unwrap();
    assert_eq!(chat.provider.heard(), [PROMPT]);

    schedule_runtime::tick(&chat.state, 180_001).await.unwrap();
    let sent = occurrences(&chat).await;
    assert_eq!(sent[0].launch_state, ScheduleLaunchStateV1::Started);
    assert_eq!(sent[0].operation_id.as_deref(), Some(queued[0].as_str()));

    schedule_runtime::tick(&chat.state, 240_000).await.unwrap();
    let next = chat.queue().await;
    assert_eq!(next.len(), 1);
    assert_ne!(next, queued);
    assert_eq!(chat.provider.heard(), [PROMPT]);
}

/// A prompt the person withdrew from the queue is not put back: its
/// occurrence says so, and the schedule goes on with the next.
#[tokio::test]
async fn a_prompt_the_person_withdrew_is_not_sent_again() {
    let chat = Chat::working().await;
    check_in(&chat).await;
    schedule_runtime::tick(&chat.state, 120_000).await.unwrap();
    let queued = chat.queue().await;
    let withdrawal = AgentCancelQueuedTurnV1 {
        schema_version: 1,
        interaction_session_id: chat.conversation.binding.interaction_session_id.clone(),
        client_message_id: AgentClientMessageIdV1::new(queued[0].clone()).unwrap(),
        notice_revision: None,
    };
    let conversations = &chat.state.agent_conversations;
    conversations.cancel_queued(&withdrawal).await.unwrap();

    schedule_runtime::tick(&chat.state, 120_001).await.unwrap();
    assert!(chat.queue().await.is_empty());
    let withdrawn = occurrences(&chat).await;
    assert_eq!(withdrawn.len(), 1, "{withdrawn:?}");
    assert_eq!(
        withdrawn[0].error_code.as_deref(),
        Some("schedule_prompt_withdrawn")
    );

    schedule_runtime::tick(&chat.state, 180_000).await.unwrap();
    assert_eq!(chat.queue().await.len(), 1);
    assert!(chat.provider.heard().is_empty());
}
