use super::*;
use dure_app::AgentCompleteTurnEffectV1;
use sqlx::Row as _;

async fn seed_old_fallback(
    store: &SqliteDomainStore,
    notice: Option<&dure_app::AgentNoticeV1>,
) -> AgentStartTurnIntentV1 {
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let input = queued_input(1);
    store
        .enqueue_agent_turn_from(
            &input,
            notice
                .is_none()
                .then_some(dure_app::AgentInputOriginV1::Person),
            notice,
        )
        .await
        .unwrap();
    let prepared = store
        .prepare_queued_agent_steer(&input.interaction_session_id, &input.runtime, 200)
        .await
        .unwrap()
        .unwrap();
    store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: input.interaction_session_id.clone(),
            runtime: input.runtime.clone(),
            client_message_id: input.client_message_id.clone(),
            state: AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(json!({"errorCode": "agent_conversation_turn_unconfirmed"})),
            updated_at_ms: 201,
        })
        .await
        .unwrap();
    let mut tx = store.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    crate::agent_queued_steer::requeue_refused_on(&mut tx, &interaction_binding(), &prepared, 202)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    input
}

#[tokio::test]
async fn an_old_unconfirmed_fallback_does_not_wake_the_drain() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("lost-ack-agents.sqlite")).await;
    seed_old_fallback(&store, None).await;
    assert!(store.agents_with_queued_turns().await.unwrap().is_empty());
    store
        .enqueue_agent_turn(&queued_input(2), None)
        .await
        .unwrap();
    assert_eq!(
        store.agents_with_queued_turns().await.unwrap(),
        [interaction_binding().agent_id]
    );
}

/// A listing reads what waits in all its conversations at once, by index, and
/// counts only what a turn will take (#4189).
#[tokio::test]
async fn a_listing_counts_what_waits_without_an_old_unconfirmed_fallback() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("queued-waits.sqlite")).await;
    let session = seed_old_fallback(&store, None).await.interaction_session_id;
    let asked = [session.clone(), session.clone()];
    assert!(store.queued_input_waits(&[]).await.unwrap().is_empty());
    assert!(store.queued_input_waits(&asked).await.unwrap().is_empty());
    for (sequence, requested_at_ms) in [(2, 500), (3, 300)] {
        let input = AgentStartTurnIntentV1 {
            requested_at_ms,
            ..queued_input(sequence)
        };
        store.enqueue_agent_turn(&input, None).await.unwrap();
    }
    let waits = store.queued_input_waits(&asked).await.unwrap();
    assert_eq!(
        waits.into_iter().collect::<Vec<_>>(),
        [(
            session,
            dure_app::AgentQueuedInputWaitV1 {
                count: 2,
                since_ms: 300
            }
        )]
    );

    let plan = sqlx::query(sqlx::AssertSqlSafe(format!(
        "EXPLAIN QUERY PLAN {}",
        crate::agent_queue::input_waits_sql()
    )))
    .bind("[]")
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
}

/// A message whose steer the provider refused has waited since it was first
/// queued, not since the refusal (#4189).
#[tokio::test]
async fn a_refused_steer_keeps_waiting_since_it_was_first_queued() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("refused-waits.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let input = AgentStartTurnIntentV1 {
        requested_at_ms: 150,
        ..queued_input(1)
    };
    let session = input.interaction_session_id.clone();
    store.enqueue_agent_turn(&input, None).await.unwrap();
    store
        .prepare_queued_agent_steer(&session, &input.runtime, 200)
        .await
        .unwrap()
        .unwrap();
    let asked = [session.clone()];
    assert!(store.queued_input_waits(&asked).await.unwrap().is_empty());
    store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: session.clone(),
            runtime: input.runtime.clone(),
            client_message_id: input.client_message_id.clone(),
            state: AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(json!({"errorCode": "steer_refused"})),
            updated_at_ms: 201,
        })
        .await
        .unwrap();
    assert_eq!(
        store.queued_input_waits(&asked).await.unwrap()[&session],
        dure_app::AgentQueuedInputWaitV1 {
            count: 1,
            since_ms: 150
        }
    );
}

#[tokio::test]
async fn an_old_unconfirmed_fallback_does_not_hold_the_link_budget() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("lost-ack-budget.sqlite")).await;
    seed_old_fallback(&store, None).await;
    assert_eq!(
        store
            .client_link_waiting("no-inbox-match", ("queued-input-", "-1"), 0)
            .await
            .unwrap(),
        (0, 0)
    );
    let input = AgentStartTurnIntentV1 {
        client_message_id: AgentClientMessageIdV1::new("queued-input-next-1").unwrap(),
        ..queued_input(2)
    };
    store.enqueue_agent_turn(&input, None).await.unwrap();
    assert_eq!(
        store
            .client_link_waiting("no-inbox-match", ("queued-input-", "-1"), 0)
            .await
            .unwrap(),
        (0, 1)
    );
}

#[tokio::test]
async fn an_old_unconfirmed_fallback_is_not_counted_as_unread() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("lost-ack-unread.sqlite")).await;
    seed_old_fallback(&store, None).await;
    let agent = interaction_binding().agent_id;
    assert_eq!(store.unread_agent_messages(&agent).await.unwrap(), 0);
    store
        .enqueue_agent_turn(&queued_input(2), None)
        .await
        .unwrap();
    assert_eq!(store.unread_agent_messages(&agent).await.unwrap(), 1);
}

#[tokio::test]
async fn an_old_fallback_leaves_one_visible_person_or_remote_input() {
    let remote = dure_app::AgentNoticeV1::remote_message(dure_app::AgentNoticeSenderV1 {
        label: "build agent".into(),
        remote: None,
    });
    for notice in [None, Some(&remote)] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("lost-ack-visible.sqlite")).await;
        let input = seed_old_fallback(&store, notice).await;
        let page = tail(&store).await;
        assert!(page.queued_inputs.inputs.is_empty());
        let fallback = AgentClientMessageIdV1::new(dure_app::refused_steer_queue_id(
            input.client_message_id.as_str(),
        ))
        .unwrap();
        let visible = page
            .rows
            .iter()
            .filter(|row| {
                [Some(&input.client_message_id), Some(&fallback)]
                    .contains(&row.item.client_message_id.as_ref())
                    && row.item.body.is_turn_input()
            })
            .collect::<Vec<_>>();
        assert_eq!(visible.len(), 1);
        assert_eq!(
            visible[0].item.client_message_id.as_ref(),
            Some(&input.client_message_id)
        );
        if let Some(expected) = notice {
            assert!(
                matches!(&visible[0].item.body, AgentTimelineItemBodyV1::Notice { notice, markdown }
                if notice == expected && markdown == &input.input)
            );
        }
        let effect = store
            .agent_input_effect(&input.interaction_session_id, &input.client_message_id)
            .await
            .unwrap()
            .unwrap();
        assert!(dure_app::agent_input_is_unconfirmed(
            effect.provider_receipt.as_ref()
        ));
        let projected = page
            .rows
            .iter()
            .find(|row| row.item.client_message_id.as_ref() == Some(&fallback))
            .unwrap()
            .clone();
        assert!(
            matches!(&projected.item.body, AgentTimelineItemBodyV1::ProviderEvidence { namespace, kind, .. }
            if namespace == "dure.delivery" && kind == "unconfirmed")
        );
        projected.item.body.validate().unwrap();
        let before = AgentTimelineCursorV1 {
            sequence: projected.cursor.sequence + 1,
            ..projected.cursor.clone()
        };
        let one = read_page(
            &store,
            AgentTimelineReadDirectionV1::Before,
            Some(before.clone()),
            1,
        )
        .await;
        assert_eq!(one.rows.as_slice(), std::slice::from_ref(&projected));
        store.close().await;
        let store = SqliteDomainStore::open(&root.path().join("lost-ack-visible.sqlite"))
            .await
            .unwrap();
        let reopened = read_page(
            &store,
            AgentTimelineReadDirectionV1::Before,
            Some(before),
            1,
        )
        .await;
        assert_eq!(reopened.rows, [projected]);
        // The person can deliberately send the same words under a fresh ID.
        let resend = AgentStartTurnIntentV1 {
            input: input.input.clone(),
            ..queued_input(2)
        };
        store.enqueue_agent_turn(&resend, None).await.unwrap();
        let taken = store
            .prepare_queued_agent_steer(&input.interaction_session_id, &input.runtime, 300)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(taken.intent.client_message_id, resend.client_message_id);
        assert_eq!(taken.intent.input, input.input);
    }
}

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
        assert!(
            queued.is_empty(),
            "an unconfirmed fallback is not waiting to send"
        );
        if old_fallback {
            let canceled = store
                .cancel_queued_agent_turn(
                    &AgentCancelQueuedTurnV1 {
                        schema_version: 1,
                        interaction_session_id: input.interaction_session_id.clone(),
                        client_message_id: AgentClientMessageIdV1::new(
                            dure_app::refused_steer_queue_id(input.client_message_id.as_str()),
                        )
                        .unwrap(),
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
        crate::agent_queue::next_input_sql(),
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
    let plan = sqlx::query(sqlx::AssertSqlSafe(format!(
        "EXPLAIN QUERY PLAN {}",
        crate::remote_message_notices::unconfirmed_fallback_sql(),
    )))
    .bind(interaction_binding().interaction_session_id.as_str())
    .bind("queued-input-1-queued")
    .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
    .fetch_all(&store.pool)
    .await
    .unwrap();
    let details: Vec<String> = plan.iter().map(|row| row.get("detail")).collect();
    for table in ["queued", "source"] {
        assert!(
            details
                .iter()
                .any(|line| line.contains(&format!("SEARCH {table} USING"))
                    && line.contains("interaction_session_id=? AND client_message_id=?")),
            "{details:?}"
        );
        assert!(
            !details
                .iter()
                .any(|line| line.contains(&format!("SCAN {table}"))),
            "{details:?}"
        );
    }
}
