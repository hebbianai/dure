//! A schedule's prompt in the conversation of an agent that exists (#3508):
//! it takes a turn of its own, at most one waits, and its occurrence says
//! what became of it.
use super::*;
use crate::schedule_runtime::{self, ScheduleForm};
use dure_app::{AgentTimelineItemBodyV1, ScheduleLaunchStateV1, ScheduleOccurrenceRecordV2};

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

/// The prompt is never sent on top of a running turn, nor left in the
/// conversation's queue, whose oldest input a running turn takes: its
/// occurrence keeps it. While it waits, a later occurrence says it was
/// merged. Once the agent is at rest the prompt starts a turn of its own,
/// its occurrence is over under the prompt's ID, and the next one waits for
/// that turn.
#[tokio::test]
async fn a_prompt_waits_for_the_agent_to_be_at_rest_and_later_ones_are_merged_into_it() {
    let mut chat = Chat::working().await;
    check_in(&chat).await;

    schedule_runtime::tick(&chat.state, 120_000).await.unwrap();
    // The next tick of its minute claims the occurrence again, and leaves
    // it waiting.
    schedule_runtime::tick(&chat.state, 150_000).await.unwrap();
    let waiting = occurrences(&chat).await;
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert_eq!(waiting[0].launch_state, ScheduleLaunchStateV1::Pending);
    assert_eq!(
        waiting[0].agent_id.as_ref(),
        Some(&chat.conversation.binding.agent_id)
    );

    schedule_runtime::tick(&chat.state, 180_000).await.unwrap();
    let both = occurrences(&chat).await;
    assert_eq!(both.len(), 2, "{both:?}");
    assert_eq!(both[0].launch_state, ScheduleLaunchStateV1::Pending);
    assert_eq!(
        both[1].error_code.as_deref(),
        Some("schedule_prompt_merged")
    );

    // The running turn takes queued input, and finds none of the schedule's.
    assert!(chat.queue().await.is_empty());
    let conversations = &chat.state.agent_conversations;
    let _ = conversations
        .start_queued_turn(&chat.conversation.binding)
        .await;
    assert!(
        chat.provider.heard().is_empty(),
        "not into the running turn"
    );

    let finished = chat
        .conversation
        .lifecycle("finished", AgentTimelineLifecycleStateV1::TurnCompleted);
    chat.conversation.commit(&chat.state, vec![finished]).await;
    schedule_runtime::tick(&chat.state, 180_001).await.unwrap();
    assert_eq!(chat.provider.heard(), [PROMPT]);
    let sent = occurrences(&chat).await;
    assert_eq!(sent[0].launch_state, ScheduleLaunchStateV1::Started);
    let sent_as = sent[0].operation_id.clone().unwrap();
    assert!(sent_as.starts_with("schedule-prompt-"), "{sent_as}");
    let turn = chat
        .page()
        .await
        .active_turn
        .expect("the prompt's own turn");
    assert_eq!(turn.turn_id.as_str(), sent_as);

    schedule_runtime::tick(&chat.state, 240_000).await.unwrap();
    let next = occurrences(&chat).await;
    assert_eq!(next.len(), 3, "{next:?}");
    assert_eq!(next[2].launch_state, ScheduleLaunchStateV1::Pending);
    assert_eq!(chat.provider.heard(), [PROMPT]);
}

/// A turn that stopped at a usage limit would only stop the next one too:
/// the prompt waits until a turn has run since, and is sent then.
#[tokio::test]
async fn a_prompt_waits_while_the_agents_last_turn_stopped_at_a_usage_limit() {
    let mut chat = Chat::working().await;
    check_in(&chat).await;
    let limited = chat.conversation.row(
        "limited",
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::TurnFailed,
            detail: Some("usage_limit".into()),
        },
    );
    chat.conversation.commit(&chat.state, vec![limited]).await;

    schedule_runtime::tick(&chat.state, 120_000).await.unwrap();
    assert!(chat.provider.heard().is_empty(), "not at the limit");
    let waiting = occurrences(&chat).await;
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert_eq!(waiting[0].launch_state, ScheduleLaunchStateV1::Pending);

    let after_the_reset = vec![
        chat.conversation
            .lifecycle("started-2", AgentTimelineLifecycleStateV1::TurnStarted),
        chat.conversation
            .lifecycle("finished-2", AgentTimelineLifecycleStateV1::TurnCompleted),
    ];
    chat.conversation.commit(&chat.state, after_the_reset).await;
    schedule_runtime::tick(&chat.state, 120_001).await.unwrap();
    assert_eq!(chat.provider.heard(), [PROMPT]);
    let sent = occurrences(&chat).await;
    assert_eq!(sent[0].launch_state, ScheduleLaunchStateV1::Started);
}

/// Nothing runs the conversation of an agent whose runtime has to start
/// first, so its prompt waits in the queue that starts it. One withdrawn
/// there is not put back: its occurrence says so, and the schedule goes on
/// with the next.
#[tokio::test]
async fn a_prompt_withdrawn_from_the_queue_is_not_sent_again() {
    let chat = Chat::idle().await;
    check_in(&chat).await;
    let binding = &chat.conversation.binding;
    let runtimes = &chat.state.agent_conversation_runtimes;
    assert!(
        runtimes
            .retire(&binding.interaction_session_id, &binding.runtime)
            .unwrap()
    );

    schedule_runtime::tick(&chat.state, 120_000).await.unwrap();
    let queued = chat.queue().await;
    assert_eq!(queued.len(), 1);
    let waiting = occurrences(&chat).await;
    assert_eq!(waiting[0].launch_state, ScheduleLaunchStateV1::Pending);
    let withdrawal = AgentCancelQueuedTurnV1 {
        schema_version: 1,
        interaction_session_id: binding.interaction_session_id.clone(),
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
