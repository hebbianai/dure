use super::*;
use dure_app::AgentCompleteTurnEffectV1;
use sqlx::Row as _;

#[tokio::test]
async fn an_unconfirmed_drain_and_its_old_fallback_never_replay_after_restart() {
    for old_fallback in [false, true] {
        let root = TempDir::new().unwrap();
        let path = root.path().join("lost-ack.sqlite");
        let store = provision(&path).await;
        store
            .record_agent_turn_intent(&start_turn(), None)
            .await
            .unwrap();
        let input = queued_input(1);
        store.enqueue_agent_turn(&input, None).await.unwrap();
        let prepared = store
            .prepare_queued_agent_steer(&input.interaction_session_id, &input.runtime, 200)
            .await
            .unwrap()
            .unwrap();
        let provider_receipt = json!({"errorCode": "agent_conversation_turn_unconfirmed"});
        let completion = AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: input.interaction_session_id.clone(),
            runtime: input.runtime.clone(),
            client_message_id: input.client_message_id.clone(),
            state: AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(provider_receipt.clone()),
            updated_at_ms: 201,
        };
        for _ in 0..2 {
            let completed = store.complete_agent_turn_effect(&completion).await.unwrap();
            assert_eq!(completed.state, AgentTurnEffectStateV1::Failed);
            assert_eq!(completed.provider_receipt.as_ref(), Some(&provider_receipt));
            assert!(tail(&store).await.queued_inputs.inputs.is_empty());
        }
        if old_fallback {
            // Reproduce the rows an older completion path wrote, without a migration.
            let mut tx = store.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
            crate::agent_queued_steer::requeue_refused_on(
                &mut tx,
                &interaction_binding(),
                &prepared,
                202,
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();
        }
        store.close().await;
        let store = SqliteDomainStore::open(&path).await.unwrap();
        assert!(
            store
                .prepare_queued_agent_steer(&input.interaction_session_id, &input.runtime, 203,)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            !store
                .has_queued_agent_turns(&input.interaction_session_id)
                .await
                .unwrap()
        );
        store
            .replace_agent_interaction_runtime(&AgentRuntimeReplacementV1 {
                schema_version: 1,
                interaction_session_id: input.interaction_session_id.clone(),
                expected_binding_revision: 1,
                source: runtime(1),
                source_execution_profile: interaction_binding().execution_profile,
                target: runtime(2),
                target_execution_profile: AgentExecutionProfileV1::ProviderDefault,
                provider_conversation_ref: Some("conversation-1".into()),
                replaced_at_ms: 250,
                target_provider_id: None,
            })
            .await
            .unwrap();
        assert!(
            store
                .prepare_queued_agent_turn(&input.interaction_session_id, &runtime(2), 300,)
                .await
                .unwrap()
                .is_none()
        );
        let retry = AgentStartTurnIntentV1 {
            runtime: runtime(2),
            ..queued_input(2)
        };
        store.enqueue_agent_turn(&retry, None).await.unwrap();
        let taken = store
            .prepare_queued_agent_turn(&input.interaction_session_id, &runtime(2), 301)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(taken.intent.client_message_id, retry.client_message_id);
        let queued = tail(&store).await.queued_inputs.inputs;
        assert_eq!(queued.len(), usize::from(old_fallback));
        if old_fallback {
            assert_eq!(queued[0].preview, input.input);
            let canceled = store
                .cancel_queued_agent_turn(
                    &AgentCancelQueuedTurnV1 {
                        schema_version: 1,
                        interaction_session_id: input.interaction_session_id.clone(),
                        client_message_id: queued[0].client_message_id.clone(),
                        notice_revision: None,
                    },
                    302,
                )
                .await
                .unwrap();
            assert_eq!(canceled.intent.input, input.input);
            assert_eq!(canceled.state, AgentQueuedTurnStateV1::Canceled);
        }
    }
}

#[tokio::test]
async fn the_unconfirmed_fallback_filter_uses_existing_queue_and_effect_indexes() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("lost-ack-plan.sqlite")).await;
    let plan = sqlx::query(sqlx::AssertSqlSafe(format!(
        "EXPLAIN QUERY PLAN {}",
        crate::agent_queue::NEXT_INPUT,
    )))
    .bind(interaction_binding().interaction_session_id.as_str())
    .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
    .fetch_all(&store.pool)
    .await
    .unwrap();
    let details: Vec<String> = plan.iter().map(|row| row.get("detail")).collect();
    assert!(
        details
            .iter()
            .any(|line| line.contains("SEARCH queued USING INDEX agent_queued_turns_pending")),
        "{details:?}"
    );
    assert!(
        details
            .iter()
            .any(|line| line.contains("SEARCH source USING INDEX")
                && line.contains("interaction_session_id=? AND client_message_id=?")),
        "{details:?}"
    );
    assert!(
        !details.iter().any(|line| line.starts_with("SCAN ")),
        "{details:?}"
    );
}
