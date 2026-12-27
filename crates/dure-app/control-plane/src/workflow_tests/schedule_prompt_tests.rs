//! A schedule's prompt in the conversation of an agent that exists (#3508):
//! it takes a turn of its own, at most one waits, and its occurrence says
//! what became of it.
use super::*;
use crate::schedule_runtime::{self, ScheduleForm};
use dure_app::{AgentTimelineItemBodyV1, ScheduleLaunchStateV1, ScheduleOccurrenceRecordV2};

const PROMPT: &str = "How is it going?";

/// A client that names the capability, as one that reads such a schedule does.
fn knows() -> ScheduleForm {
    ScheduleForm::of(&["schedule.agent_target_v1".to_owned()])
}

/// Saves the schedule over its `revision`: on, and due every minute for the
/// chat's agent, but for what `change` says of it.
async fn save(chat: &Chat, revision: u64, change: Value) {
    let mut body = json!({
        "schemaVersion": 1, "scheduleId": "check-in", "expectedRevision": revision,
        "idempotencyKey": format!("check-in-save-{revision}"), "name": "Check-in",
        "enabled": true, "expression": "* * * * *", "timezone": "UTC",
        "agentPrompt": { "agentId": chat.conversation.binding.agent_id, "prompt": PROMPT },
    });
    for (field, value) in change.as_object().unwrap() {
        body[field] = value.clone();
    }
    schedule_runtime::invoke(&chat.state, knows(), "schedule.put", &body)
        .await
        .unwrap();
}

async fn check_in(chat: &Chat) {
    save(chat, 0, json!({})).await;
}

/// Leaves nothing running the chat's conversation, as while the agent's
/// runtime has yet to start: its input waits in the queue that starts it.
fn retire_runtime(chat: &Chat) {
    let binding = &chat.conversation.binding;
    let runtimes = &chat.state.agent_conversation_runtimes;
    let retired = runtimes.retire(&binding.interaction_session_id, &binding.runtime);
    assert!(retired.unwrap());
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
    retire_runtime(&chat);
    let binding = &chat.conversation.binding;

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

async fn reserved_prompt() -> (Chat, dure_app::AgentCompleteTurnEffectV1) {
    let chat = Chat::idle().await;
    check_in(&chat).await;
    retire_runtime(&chat);
    schedule_runtime::tick(&chat.state, 120_000).await.unwrap();
    let attempt = reserve_for_withdrawal(&chat.state, &chat.conversation.binding, false).await;
    (chat, attempt)
}

async fn assert_started_once(chat: &Chat, id: &AgentClientMessageIdV1) {
    schedule_runtime::tick(&chat.state, 120_001).await.unwrap();
    let sent = occurrences(chat).await;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].launch_state, ScheduleLaunchStateV1::Started);
    assert_eq!(sent[0].operation_id.as_deref(), Some(id.as_str()));
    assert_eq!(sent[0].error_code, None);
    assert!(chat.queue().await.is_empty());
    assert!(chat.provider.heard().is_empty());
}

#[tokio::test]
async fn a_dispatched_prompt_without_confirmation_still_started_under_its_id() {
    let (chat, mut answer) = reserved_prompt().await;
    answer.provider_receipt =
        Some(json!({"errorCode": dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE}));
    chat.state
        .store
        .complete_agent_turn_effect_with_admission(
            &answer,
            Some(dure_app::AgentTurnAdmission {
                retry: false,
                rows: vec![],
            }),
        )
        .await
        .unwrap();
    assert_started_once(&chat, &answer.client_message_id).await;
}

#[tokio::test]
async fn a_prompt_settled_as_dispatched_after_runtime_replacement_still_started() {
    let (chat, attempt) = reserved_prompt().await;
    replace_runtime(
        &chat.state,
        &chat.conversation.binding,
        chat.provider.clone(),
    )
    .await;
    let binding = chat.page().await.binding;
    let next = chat
        .state
        .agent_conversations
        .start_queued_turn(&binding)
        .await
        .unwrap();
    assert!(next.is_none());
    let kept = chat
        .state
        .agent_conversations
        .kept(&binding.interaction_session_id, &attempt.client_message_id)
        .await
        .unwrap();
    assert!(
        matches!(kept, Some(dure_app::AgentInputReceiptV1::Turn {receipt})
        if receipt.state == dure_app::AgentTurnEffectStateV1::Uncertain)
    );
    assert_started_once(&chat, &attempt.client_message_id).await;
}

#[tokio::test]
async fn a_missing_agent_explains_why_a_schedule_with_a_reserved_prompt_stopped() {
    let (chat, _) = reserved_prompt().await;
    // The conversation still exists, but the agent no longer has a managed runtime.
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(chat.state.store.database_path()),
    )
    .await
    .unwrap();
    sqlx::query("DELETE FROM agent_runtime_selections WHERE agent_id = ?1")
        .bind(chat.conversation.binding.agent_id.as_str())
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    schedule_runtime::tick(&chat.state, 120_001).await.unwrap();
    let finished = occurrences(&chat).await;
    assert_eq!(finished.len(), 1);
    assert_eq!(
        finished[0].error_code.as_deref(),
        Some("schedule_agent_not_found")
    );
    assert!(
        !chat
            .state
            .store
            .schedule(&finished[0].schedule_id)
            .await
            .unwrap()
            .unwrap()
            .enabled
    );
    assert!(chat.queue().await.is_empty());
    assert!(chat.provider.heard().is_empty());
}

#[tokio::test]
async fn a_busy_threads_waiting_copy_is_taken_back_when_its_schedule_stops() {
    for deleted in [false, true] {
        let (chat, mut answer) = reserved_prompt().await;
        answer.provider_receipt = Some(json!({"errorCode": "cloud_thread_busy"}));
        chat.state
            .store
            .complete_agent_turn_effect_with_admission(
                &answer,
                Some(dure_app::AgentTurnAdmission {
                    retry: true,
                    rows: vec![],
                }),
            )
            .await
            .unwrap();
        assert_eq!(
            chat.queue().await,
            [format!("{}-queued", answer.client_message_id)]
        );
        if deleted {
            let delete = json!({ "schemaVersion": 1, "scheduleId": "check-in", "expectedRevision": 1,
                "idempotencyKey": "check-in-delete" });
            schedule_runtime::invoke(&chat.state, knows(), "schedule.delete", &delete)
                .await
                .unwrap();
        } else {
            save(&chat, 1, json!({ "enabled": false })).await;
        }
        schedule_runtime::tick(&chat.state, 120_001).await.unwrap();
        assert!(chat.queue().await.is_empty(), "deleted={deleted}");
        let stopped = occurrences(&chat).await;
        assert_eq!(stopped.len(), 1);
        assert_eq!(
            stopped[0].error_code.as_deref(),
            Some("schedule_prompt_outdated")
        );
        assert!(chat.provider.heard().is_empty());
    }
}

#[tokio::test]
async fn withdrawal_delivery_of_a_scheduled_prompt_follows_the_attempt() {
    use dure_app::AgentTurnEffectStateV1::{Failed, Uncertain};
    for (attempt, disabled) in [(Failed, false), (Uncertain, false), (Uncertain, true)] {
        let chat = Chat::idle().await;
        check_in(&chat).await;
        retire_runtime(&chat);
        schedule_runtime::tick(&chat.state, 120_000).await.unwrap();
        let answer =
            reserve_for_withdrawal(&chat.state, &chat.conversation.binding, attempt == Failed)
                .await;
        if disabled {
            save(&chat, 1, json!({ "enabled": false })).await;
        } else {
            chat.state
                .agent_conversations
                .cancel_queued(&AgentCancelQueuedTurnV1 {
                    schema_version: 1,
                    interaction_session_id: answer.interaction_session_id.clone(),
                    client_message_id: answer.client_message_id.clone(),
                    notice_revision: None,
                })
                .await
                .unwrap();
        }
        schedule_runtime::tick(&chat.state, 120_001).await.unwrap();
        assert!(chat.queue().await.is_empty());
        let expected = if attempt == Uncertain {
            late_answers(&chat.state, answer).await;
            dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE
        } else {
            "schedule_prompt_withdrawn"
        };
        schedule_runtime::tick(&chat.state, 120_002).await.unwrap();
        let finished = occurrences(&chat).await;
        assert_eq!(finished.len(), 1);
        assert_eq!(finished[0].launch_state, ScheduleLaunchStateV1::Failed);
        assert_eq!(finished[0].operation_id, None);
        assert_eq!(
            finished[0].error_code.as_deref(),
            Some(expected),
            "{attempt:?}, disabled={disabled}"
        );
        assert!(chat.provider.heard().is_empty());
    }
}

/// A prompt waits only while its schedule asks for it: one whose schedule
/// was turned off meanwhile is not sent once the agent is at rest, and its
/// occurrence says so.
#[tokio::test]
async fn a_prompt_that_waits_is_not_sent_once_its_schedule_is_off() {
    let mut chat = Chat::working().await;
    check_in(&chat).await;
    schedule_runtime::tick(&chat.state, 120_000).await.unwrap();
    save(&chat, 1, json!({ "enabled": false })).await;
    let finished = chat
        .conversation
        .lifecycle("finished", AgentTimelineLifecycleStateV1::TurnCompleted);
    chat.conversation.commit(&chat.state, vec![finished]).await;

    schedule_runtime::tick(&chat.state, 120_001).await.unwrap();
    assert!(chat.provider.heard().is_empty(), "nothing asks for it");
    let dropped = occurrences(&chat).await;
    assert_eq!(dropped.len(), 1, "{dropped:?}");
    assert_eq!(
        dropped[0].error_code.as_deref(),
        Some("schedule_prompt_outdated")
    );
}

/// A prompt that waits in the queue for the agent's runtime to start is
/// taken back when its schedule is deleted, so that no later turn starts
/// with it.
#[tokio::test]
async fn a_queued_prompt_is_taken_back_once_its_schedule_is_deleted() {
    let chat = Chat::idle().await;
    check_in(&chat).await;
    retire_runtime(&chat);
    schedule_runtime::tick(&chat.state, 120_000).await.unwrap();
    assert_eq!(chat.queue().await.len(), 1);
    let delete = json!({ "schemaVersion": 1, "scheduleId": "check-in", "expectedRevision": 1,
        "idempotencyKey": "check-in-delete" });
    schedule_runtime::invoke(&chat.state, knows(), "schedule.delete", &delete)
        .await
        .unwrap();

    schedule_runtime::tick(&chat.state, 120_001).await.unwrap();
    assert!(chat.queue().await.is_empty());
    let dropped = occurrences(&chat).await;
    assert_eq!(dropped.len(), 1, "{dropped:?}");
    assert_eq!(
        dropped[0].error_code.as_deref(),
        Some("schedule_prompt_outdated")
    );
}

/// A turn the agent's provider refused took the prompt all the same: the
/// conversation shows it and the failure, so the occurrence is over as sent
/// and the prompt is not started again.
#[tokio::test]
async fn a_prompt_whose_turn_the_provider_refused_is_not_started_again() {
    let chat = Chat::idle().await;
    check_in(&chat).await;
    *chat.provider.refusal.lock().unwrap() = Some("provider_unavailable");

    schedule_runtime::tick(&chat.state, 120_000).await.unwrap();
    schedule_runtime::tick(&chat.state, 120_001).await.unwrap();
    assert!(chat.provider.heard().is_empty());
    assert!(chat.queue().await.is_empty());
    let refused = occurrences(&chat).await;
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(refused[0].launch_state, ScheduleLaunchStateV1::Started);
    let shown = chat.page().await.rows.into_iter();
    let shown = shown.filter(|row| {
        matches!(&row.item.body, AgentTimelineItemBodyV1::Message { markdown, .. } if markdown == PROMPT)
    });
    assert_eq!(shown.count(), 1, "the conversation shows the prompt once");
}

/// A prompt asked for by hand is sent though its schedule is off: only the
/// occurrences the schedule itself is due for stop with it.
#[tokio::test]
async fn a_prompt_asked_for_by_hand_is_sent_though_its_schedule_is_off() {
    let chat = Chat::idle().await;
    check_in(&chat).await;
    save(&chat, 1, json!({ "enabled": false })).await;
    let now = json!({ "schemaVersion": 1, "scheduleId": "check-in", "expectedRevision": 2,
        "idempotencyKey": "check-in-now" });
    schedule_runtime::invoke(&chat.state, knows(), "schedule.run_once", &now)
        .await
        .unwrap();

    schedule_runtime::tick(&chat.state, 120_000).await.unwrap();
    assert_eq!(chat.provider.heard(), [PROMPT]);
    let sent = occurrences(&chat).await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].launch_state, ScheduleLaunchStateV1::Started);
}

/// A prompt waits while its schedule sends that prompt: a new name for the
/// schedule leaves it waiting, and a new prompt ends it, for the next
/// occurrence to send the new one.
#[tokio::test]
async fn a_prompt_that_waits_is_kept_until_its_schedule_sends_another() {
    let chat = Chat::working().await;
    check_in(&chat).await;
    schedule_runtime::tick(&chat.state, 120_000).await.unwrap();

    save(&chat, 1, json!({ "name": "Hourly check-in" })).await;
    schedule_runtime::tick(&chat.state, 120_001).await.unwrap();
    let kept = occurrences(&chat).await;
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(kept[0].launch_state, ScheduleLaunchStateV1::Pending);

    let agent = &chat.conversation.binding.agent_id;
    let other = json!({ "agentPrompt": { "agentId": agent, "prompt": "What is left?" } });
    save(&chat, 2, other).await;
    schedule_runtime::tick(&chat.state, 120_002).await.unwrap();
    let dropped = occurrences(&chat).await;
    assert_eq!(dropped.len(), 1, "{dropped:?}");
    assert_eq!(
        dropped[0].error_code.as_deref(),
        Some("schedule_prompt_outdated")
    );
}
