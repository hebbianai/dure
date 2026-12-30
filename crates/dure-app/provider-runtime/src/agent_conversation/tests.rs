use super::test_support::*;
use super::*;
use dure_app::*;
use serde_json::{Value, json};
use std::time::Duration;
use tempfile::TempDir;
use tokio::sync::Notify;

#[test]
fn oversized_provider_diagnostic_still_fits_the_durable_failure_receipt() {
    let error = AgentProviderCommandErrorV1::new("x".repeat(1000), "\0💥".repeat(100_000));
    assert_eq!(error.code, format!("{}…", "x".repeat(256)));
    assert_eq!(error.detail, format!("{}…", "\0💥".repeat(4096)));
    let completion = AgentCompleteTurnEffectV1 {
        schema_version: 1,
        interaction_session_id: intent().interaction_session_id,
        runtime: runtime(),
        client_message_id: intent().client_message_id,
        state: AgentTurnEffectStateV1::Failed,
        provider_receipt: Some(error.receipt()),
        updated_at_ms: 11,
    };
    completion.validate().unwrap();
    assert!(
        serde_json::to_vec(completion.provider_receipt.as_ref().unwrap())
            .unwrap()
            .len()
            < dure_app::MAX_AGENT_TIMELINE_JSON_BYTES_V1
    );
}

#[tokio::test]
async fn state_notifications_skip_live_text_only_bursts_without_lagging() {
    let root = TempDir::new().unwrap();
    let store = fixture(&root.path().join("state-notifications.sqlite")).await;
    let service = AgentConversationService::new(Arc::clone(&store));
    let mut state_rx = service.subscribe_state();
    let mut all_rx = service.subscribe();
    let session_id = intent().interaction_session_id;
    let cursor = timeline(&service).await.final_cursor;

    // Emit more LiveText-only notifications than the channel capacity so a raw
    // subscriber lags, while state_rx remains completely unlagged.
    for _ in 0..(SUBSCRIPTION_CAPACITY + 64) {
        service.publish_after_commit(
            session_id.clone(),
            cursor.clone(),
            vec![AgentConversationNotificationKindV1::LiveText],
        );
    }
    service.publish_after_commit(
        session_id,
        cursor,
        vec![AgentConversationNotificationKindV1::Timeline],
    );

    assert!(matches!(
        all_rx.try_recv(),
        Err(broadcast::error::TryRecvError::Lagged(_))
    ));
    let received = state_rx.try_recv().expect("state change delivered cleanly");
    assert_eq!(
        received.kinds,
        vec![AgentConversationNotificationKindV1::Timeline]
    );
    assert!(matches!(
        state_rx.try_recv(),
        Err(broadcast::error::TryRecvError::Empty)
    ));
}

#[derive(Default)]
struct SilentSteerProvider {
    replies: TurnReplies,
    steered: Notify,
}

impl AgentProviderCommands for SilentSteerProvider {
    fn turn_replies(&self) -> Option<(&TurnReplies, Duration)> {
        Some((&self.replies, Duration::from_secs(30)))
    }

    fn start_turn<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
        _intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async { Ok(json!({})) })
    }

    fn steers(&self) -> bool {
        true
    }

    fn steer_turn<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
        _intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async move {
            self.steered.notify_one();
            std::future::pending().await
        })
    }

    fn answer_pending<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
        _intent: &'a AgentPendingAnswerIntentV1,
        _request: &'a AgentPendingRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async { Ok(Value::Null) })
    }

    fn interrupt_turn<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
        _request: &'a AgentInterruptTurnRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async { Ok(Value::Null) })
    }
}

#[tokio::test]
async fn background_steer_after_turn_end_settles_before_returning_at_deadline() {
    let root = TempDir::new().unwrap();
    let store = fixture(&root.path().join("end-first.sqlite")).await;
    let service = Arc::new(AgentConversationService::new(Arc::clone(&store)));
    let provider = Arc::new(SilentSteerProvider::default());
    provider.replies.attach(provider.clone());

    let start = intent();
    service
        .start_turn(provider.as_ref(), &start, None)
        .await
        .unwrap();

    let steer_intent = AgentStartTurnIntentV1 {
        client_message_id: AgentClientMessageIdV1::new("steer-fake-1").unwrap(),
        input: "Follow up".into(),
        requested_at_ms: 11,
        ..start.clone()
    };
    let steer = tokio::spawn({
        let service = Arc::clone(&service);
        let provider = Arc::clone(&provider);
        let steer_intent = steer_intent.clone();
        async move {
            service
                .steer_background_turn_from(provider.as_ref(), &steer_intent, None)
                .await
        }
    });
    provider.steered.notified().await;

    // Ending the turn before the deadline keeps the steer open until the deadline.
    provider.replies.ended.send_replace(());
    tokio::task::yield_now().await;
    assert_eq!(
        store
            .agent_input_effect(
                &steer_intent.interaction_session_id,
                &steer_intent.client_message_id,
            )
            .await
            .unwrap()
            .unwrap()
            .state,
        AgentTurnEffectStateV1::Prepared
    );
    assert!(
        store
            .read_queued_agent_turns(&steer_intent.interaction_session_id, 0)
            .await
            .unwrap()
            .inputs
            .is_empty()
    );

    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(31)).await;
    tokio::time::resume();

    // Once the deadline expires after turn end, execute_turn must finish the
    // local settlement instead of returning Uncertain while the task commits.
    let outcome = steer.await.unwrap();
    assert!(
        matches!(
            outcome,
            Err(AgentConversationErrorV1::Provider(ref error)) if error.code == STEER_UNANSWERED
        ),
        "expected settled steer_unanswered error, got {outcome:?}"
    );
    assert_eq!(
        store
            .agent_input_effect(
                &steer_intent.interaction_session_id,
                &steer_intent.client_message_id,
            )
            .await
            .unwrap()
            .unwrap()
            .state,
        AgentTurnEffectStateV1::Failed
    );
    assert_eq!(
        store
            .read_queued_agent_turns(&steer_intent.interaction_session_id, 0)
            .await
            .unwrap()
            .inputs
            .len(),
        1
    );
}

#[tokio::test]
async fn background_steer_before_turn_end_returns_uncertain_at_deadline() {
    let root = TempDir::new().unwrap();
    let store = fixture(&root.path().join("deadline-first.sqlite")).await;
    let service = Arc::new(AgentConversationService::new(Arc::clone(&store)));
    let provider = Arc::new(SilentSteerProvider::default());
    provider.replies.attach(provider.clone());

    let start = intent();
    service
        .start_turn(provider.as_ref(), &start, None)
        .await
        .unwrap();

    let steer_intent = AgentStartTurnIntentV1 {
        client_message_id: AgentClientMessageIdV1::new("steer-fake-2").unwrap(),
        input: "Follow up".into(),
        requested_at_ms: 11,
        ..start.clone()
    };
    let steer = tokio::spawn({
        let service = Arc::clone(&service);
        let provider = Arc::clone(&provider);
        let steer_intent = steer_intent.clone();
        async move {
            service
                .steer_background_turn_from(provider.as_ref(), &steer_intent, None)
                .await
        }
    });
    provider.steered.notified().await;

    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(31)).await;
    tokio::time::resume();

    let receipt = steer.await.unwrap().unwrap();
    assert_eq!(receipt.state, AgentTurnEffectStateV1::Uncertain);
    assert_eq!(
        store
            .agent_input_effect(
                &steer_intent.interaction_session_id,
                &steer_intent.client_message_id,
            )
            .await
            .unwrap()
            .unwrap()
            .state,
        AgentTurnEffectStateV1::Prepared
    );
    assert!(
        store
            .read_queued_agent_turns(&steer_intent.interaction_session_id, 0)
            .await
            .unwrap()
            .inputs
            .is_empty()
    );

    provider.replies.ended.send_replace(());
    tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            if store
                .agent_input_effect(
                    &steer_intent.interaction_session_id,
                    &steer_intent.client_message_id,
                )
                .await
                .unwrap()
                .unwrap()
                .state
                == AgentTurnEffectStateV1::Failed
                && store
                    .read_queued_agent_turns(&steer_intent.interaction_session_id, 0)
                    .await
                    .unwrap()
                    .inputs
                    .len()
                    == 1
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}
