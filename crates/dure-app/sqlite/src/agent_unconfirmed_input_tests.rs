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
    crate::agent_queued_steer::requeue_refused_on(
        &mut tx,
        false,
        &interaction_binding(),
        &prepared,
        202,
    )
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
                false,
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

async fn reserve_head(store: &SqliteDomainStore, first: &AgentStartTurnIntentV1) {
    store
        .enqueue_agent_turn(first, Some(dure_app::AgentInputOriginV1::Person))
        .await
        .unwrap();
    store
        .enqueue_agent_turn(&queued_input(2), None)
        .await
        .unwrap();
    let attempt = store
        .prepare_queued_agent_turn_with_admission(
            &first.interaction_session_id,
            &first.runtime,
            180,
            true,
            None,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(attempt.intent.client_message_id, first.client_message_id);
    assert!(attempt.newly_prepared);
}

#[tokio::test]
async fn canceling_a_prepared_input_keeps_the_private_owner_out_of_its_receipt() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("cancel.sqlite")).await;
    let first = queued_input(1);
    reserve_head(&store, &first).await;
    store
        .cancel_queued_agent_turn_unless(&cancel(&first), 190, &|_| false)
        .await
        .unwrap();
    let effect = store
        .agent_input_effect(&first.interaction_session_id, &first.client_message_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(effect.state, AgentTurnEffectStateV1::Uncertain);
    assert_eq!(effect.provider_receipt, None);
}

#[tokio::test]
async fn agent_queue_inspection_skips_a_stale_reservation_without_settling_it() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("inspect.sqlite")).await;
    let first = queued_input(1);
    let session = &first.interaction_session_id;
    reserve_head(&store, &first).await;
    store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 190))
        .await
        .unwrap();
    let before = tail(&store).await;
    let next = queued_input(2);
    let inspected = store
        .inspect_agent_input_with_wait(
            session,
            &next.client_message_id,
            Some(&|_| Some(dure_app::AgentQueueRuntimeV1::default())),
        )
        .await
        .unwrap();
    assert_eq!(inspected.wait, None);
    assert_eq!(tail(&store).await, before);
    let started = store
        .prepare_queued_agent_turn(session, &runtime(2), 200)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(started.intent.client_message_id, next.client_message_id);
}

#[tokio::test]
async fn a_replaced_runtime_settles_an_unanswered_queue_head_once_and_sends_the_next() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("replaced.sqlite");
    let store = provision(&path).await;
    let first = queued_input(1);
    let session = &first.interaction_session_id;
    reserve_head(&store, &first).await;
    // Resume on a backend that did not call interrupted_turn before replacement.
    store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 190))
        .await
        .unwrap();
    store.close().await;
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let next = store
        .prepare_queued_agent_turn_with_admission(session, &runtime(2), 200, true, None)
        .await
        .unwrap()
        .expect("the second input must be able to start");
    assert_eq!(
        next.intent.client_message_id,
        queued_input(2).client_message_id
    );
    assert!(next.newly_prepared);
    store
        .complete_agent_turn_effect_with_admission(
            &AgentCompleteTurnEffectV1 {
                schema_version: 1,
                interaction_session_id: session.clone(),
                runtime: runtime(2),
                client_message_id: next.intent.client_message_id.clone(),
                state: AgentTurnEffectStateV1::Accepted,
                provider_receipt: Some(json!({"started":true})),
                updated_at_ms: 201,
            },
            Some(dure_app::AgentTurnAdmission {
                retry: false,
                rows: vec![],
            }),
        )
        .await
        .unwrap();
    let page = tail(&store).await;
    assert!(page.queued_inputs.inputs.is_empty());
    assert_eq!(
        page.active_turn.unwrap().client_message_id,
        next.intent.client_message_id
    );
    let inputs: Vec<_> = page
        .rows
        .iter()
        .filter(|r| r.item.body.is_turn_input())
        .map(|r| r.item.client_message_id.as_ref().unwrap())
        .collect();
    assert_eq!(
        inputs,
        [&first.client_message_id, &next.intent.client_message_id]
    );
    store
        .replace_agent_interaction_runtime(&replacement(2, 3, 2, 210))
        .await
        .unwrap();
    assert!(
        store
            .prepare_queued_agent_turn(session, &runtime(3), 220)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        matches!(store.inspect_agent_input(session, &first.client_message_id).await.unwrap(),
        Some(dure_app::AgentInputReceiptV1::Turn { receipt }) if receipt.state == AgentTurnEffectStateV1::Uncertain)
    );
    let after = tail(&store).await;
    assert_eq!(
        after
            .rows
            .iter()
            .filter(
                |r| r.item.client_message_id.as_ref() == Some(&first.client_message_id)
                    && matches!(&r.item.body, AgentTimelineItemBodyV1::Error { code, .. }
            if code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
            )
            .count(),
        1
    );
}

#[tokio::test]
async fn a_waiting_input_can_be_withdrawn_after_its_runtime_was_replaced() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("withdraw.sqlite")).await;
    let first = queued_input(1);
    reserve_head(&store, &first).await;
    store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 190))
        .await
        .unwrap();
    for at in [191, 192] {
        let withdrawn = store
            .cancel_queued_agent_turn(&cancel(&first), at)
            .await
            .unwrap();
        assert_eq!(withdrawn.state, AgentQueuedTurnStateV1::Canceled);
        assert!(matches!(
            store
                .inspect_agent_input(&first.interaction_session_id, &first.client_message_id)
                .await
                .unwrap(),
            Some(dure_app::AgentInputReceiptV1::Turn { receipt })
                if receipt.state == AgentTurnEffectStateV1::Uncertain
        ));
    }
    let next = store
        .prepare_queued_agent_turn(&first.interaction_session_id, &runtime(2), 200)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        next.intent.client_message_id,
        queued_input(2).client_message_id
    );
}

#[tokio::test]
async fn a_replaced_queue_head_is_settled_even_if_nothing_follows_it() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("last.sqlite")).await;
    let first = queued_input(1);
    reserve_head(&store, &first).await;
    store
        .cancel_queued_agent_turn(&cancel(&queued_input(2)), 185)
        .await
        .unwrap();
    store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 190))
        .await
        .unwrap();
    for at in [200, 201] {
        assert!(
            store
                .prepare_queued_agent_turn(&first.interaction_session_id, &runtime(2), at)
                .await
                .unwrap()
                .is_none()
        );
        assert!(store.agents_with_queued_turns().await.unwrap().is_empty());
    }
    let page = tail(&store).await;
    assert_eq!(
        page.rows
            .iter()
            .filter(|r| r.item.body.is_turn_input())
            .count(),
        1
    );
    assert!(page.active_turn.is_none());
}

#[tokio::test]
async fn a_cloud_refusal_page_uses_the_timeline_range_and_effect_primary_keys() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("refusals.sqlite")).await;
    let plan = sqlx::query(sqlx::AssertSqlSafe(format!(
        "EXPLAIN QUERY PLAN {}",
        crate::remote_message_notices::CLOUD_REFUSALS
    )))
    .bind(interaction_binding().interaction_session_id.as_str())
    .bind(interaction_binding().timeline_epoch.as_str())
    .bind(10_i64)
    .bind(20_i64)
    .fetch_all(&store.pool)
    .await
    .unwrap();
    let details: Vec<String> = plan.iter().map(|row| row.get("detail")).collect();
    println!("{details:?}");
    assert_eq!(details.len(), 2, "{details:?}");
    assert!(
        details[0].contains("SEARCH r USING")
            && details[0].contains(
                "interaction_session_id=? AND timeline_epoch=? AND sequence>? AND sequence<?"
            ),
        "{details:?}"
    );
    assert!(
        details[1].contains("SEARCH e USING")
            && details[1].contains("interaction_session_id=? AND client_message_id=?"),
        "{details:?}"
    );
}

/// The rows in which the conversation says that a message's delivery could
/// not be confirmed, each as the message it stands under and its turn.
async fn said_unconfirmed(store: &SqliteDomainStore) -> Vec<(String, String, i64)> {
    let rows = tail(store).await.rows.into_iter();
    rows.filter(|row| {
        matches!(&row.item.body, dure_app::AgentTimelineItemBodyV1::Error { code, .. }
            if code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
    })
    .map(|row| {
        (
            row.item.client_message_id.unwrap().to_string(),
            row.item.turn_id.unwrap().to_string(),
            row.cursor.sequence,
        )
    })
    .collect()
}

fn left_unconfirmed(input: &AgentStartTurnIntentV1) -> AgentCompleteTurnEffectV1 {
    AgentCompleteTurnEffectV1 {
        schema_version: 1,
        interaction_session_id: input.interaction_session_id.clone(),
        runtime: input.runtime.clone(),
        client_message_id: input.client_message_id.clone(),
        state: AgentTurnEffectStateV1::Failed,
        provider_receipt: Some(json!({
            "errorCode": dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE
        })),
        updated_at_ms: 201,
    }
}

/// How many inputs carry the mark of what a client sent.
async fn sent_marks(store: &SqliteDomainStore) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM agent_sent_inputs")
        .fetch_one(&store.pool)
        .await
        .unwrap()
}

/// A message that waited in the queue joined a running turn, and its steer
/// was left unconfirmed (#4301). Nobody waits for that steer, so the write
/// that records it says under the message that its delivery could not be
/// confirmed. Nothing is queued. So it is for the person's own message and
/// for one a client sent, such as another agent's `dure send`.
#[tokio::test]
async fn a_drain_left_unconfirmed_says_so_under_its_message_and_queues_nothing() {
    use dure_app::AgentQueuedInputRouteV1::{Backend, Sent};
    for (origin, route) in [
        (Some(dure_app::AgentInputOriginV1::Person), Backend(None)),
        (None, Sent),
    ] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("unconfirmed-drain.sqlite")).await;
        store
            .record_agent_turn_intent(&start_turn(), None)
            .await
            .unwrap();
        let input = queued_input(1);
        store
            .queue_agent_input(&input, origin, route)
            .await
            .unwrap();
        let prepared = store
            .prepare_queued_agent_steer(&input.interaction_session_id, &input.runtime, 200)
            .await
            .unwrap()
            .unwrap();
        // Told twice, as a caller that lost the store's answer tells it.
        for _ in 0..2 {
            let effect = store
                .complete_agent_turn_effect(&left_unconfirmed(&input))
                .await
                .unwrap();
            // The effect still names the message's own row.
            assert_eq!(effect.timeline_cursor, prepared.timeline_cursor);
        }
        assert!(tail(&store).await.queued_inputs.inputs.is_empty());
        let said = said_unconfirmed(&store).await;
        assert_eq!(said.len(), 1, "{origin:?} {said:?}");
        let (message, turn, sequence) = &said[0];
        let words = tail(&store).await.rows.into_iter().find_map(|row| {
            match (row.cursor.sequence == *sequence, row.item.body) {
                (true, dure_app::AgentTimelineItemBodyV1::Error { message: words, .. }) => {
                    Some(words)
                }
                _ => None,
            }
        });
        assert_eq!(
            words.as_deref(),
            Some(dure_app::AGENT_INPUT_UNCONFIRMED_WORDS)
        );
        assert_eq!(message, input.client_message_id.as_str());
        assert_eq!(turn, start_turn().turn_id.as_str());
        assert!(*sequence > prepared.timeline_cursor.sequence);
        // The mark of what a client sent is read for that row and then gone.
        assert_eq!(sent_marks(&store).await, 0);
    }
}

/// The list of conversations asks, by agent, whether nobody knows if a
/// provider took an input (#4301). Not while it waits or is being handed
/// over. Yes once its hand-over ended without an answer, as a steer or as a
/// turn's first message. No more once an edit of it waits, which will be
/// given, or once a provider took one.
#[tokio::test]
async fn an_input_is_unconfirmed_once_its_hand_over_ended_without_an_answer() {
    use dure_app::AgentQueuedInputRouteV1::Backend;
    let person = Some(dure_app::AgentInputOriginV1::Person);
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("unconfirmed-read.sqlite")).await;
    let agent = interaction_binding().agent_id;
    let unconfirmed = async |of: &AgentStartTurnIntentV1| {
        let read = store.agent_input_unconfirmed(&agent, &of.client_message_id);
        read.await.unwrap()
    };
    let (first, input) = (start_turn(), queued_input(1));
    assert!(!unconfirmed(&first).await);
    store.record_agent_turn_intent(&first, None).await.unwrap();
    assert!(!unconfirmed(&first).await);
    store
        .queue_agent_input(&input, person, Backend(None))
        .await
        .unwrap();
    assert!(!unconfirmed(&input).await);
    store
        .prepare_queued_agent_steer(&input.interaction_session_id, &input.runtime, 200)
        .await
        .unwrap()
        .unwrap();
    assert!(!unconfirmed(&input).await);
    store
        .complete_agent_turn_effect(&left_unconfirmed(&input))
        .await
        .unwrap();
    assert!(unconfirmed(&input).await);

    let edit = AgentStartTurnIntentV1 {
        turn_id: AgentTurnIdV1::new("edited-turn").unwrap(),
        client_message_id: AgentClientMessageIdV1::new(format!(
            "{}1",
            dure_app::edited_input_prefix(input.client_message_id.as_str())
        ))
        .unwrap(),
        ..input.clone()
    };
    store
        .queue_agent_input(&edit, person, Backend(None))
        .await
        .unwrap();
    assert!(!unconfirmed(&input).await);
    store
        .prepare_queued_agent_steer(&edit.interaction_session_id, &edit.runtime, 300)
        .await
        .unwrap()
        .unwrap();
    store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            state: AgentTurnEffectStateV1::Accepted,
            provider_receipt: Some(json!({"accepted": true})),
            updated_at_ms: 301,
            ..left_unconfirmed(&edit)
        })
        .await
        .unwrap();
    assert!(!unconfirmed(&input).await);
    assert_eq!(
        store
            .agent_input_taken(&agent, &input.client_message_id)
            .await
            .unwrap(),
        Some(true)
    );

    // The turn's first message, whose hand-over is still being made: it
    // waits, also when the store is told of it once more. Once its runtime
    // was replaced under it, nobody learned how the hand-over ended, and
    // such a message is never given again.
    assert!(!unconfirmed(&first).await);
    store.record_agent_turn_intent(&first, None).await.unwrap();
    assert!(!unconfirmed(&first).await);
    store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 400))
        .await
        .unwrap();
    assert!(unconfirmed(&first).await);
}

/// A retry an older backend queued behind an unconfirmed input is never
/// given, so the input stays one of which nobody knows whether it arrived.
#[tokio::test]
async fn an_old_unconfirmed_fallback_leaves_its_input_unconfirmed() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("unconfirmed-read-old.sqlite")).await;
    let input = seed_old_fallback(&store, None).await;
    let agent = interaction_binding().agent_id;
    assert!(
        store
            .agent_input_unconfirmed(&agent, &input.client_message_id)
            .await
            .unwrap()
    );
}

/// Dure's own input that joined a running turn has no sender to tell: one
/// its provider left unconfirmed stays as it was, with no row and nothing
/// queued.
#[tokio::test]
async fn dures_own_drain_left_unconfirmed_adds_no_row() {
    use dure_app::AgentQueuedInputRouteV1::Backend;
    let from = dure_app::AgentNoticeSenderV1 {
        label: "build agent".into(),
        remote: None,
    };
    let notice = dure_app::AgentNoticeV1::remote_message(from);
    for route in [Backend(None), Backend(Some(&notice))] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("unconfirmed-own-drain.sqlite")).await;
        store
            .record_agent_turn_intent(&start_turn(), None)
            .await
            .unwrap();
        let input = queued_input(1);
        store.queue_agent_input(&input, None, route).await.unwrap();
        store
            .prepare_queued_agent_steer(&input.interaction_session_id, &input.runtime, 200)
            .await
            .unwrap()
            .unwrap();
        store
            .complete_agent_turn_effect(&left_unconfirmed(&input))
            .await
            .unwrap();
        assert!(said_unconfirmed(&store).await.is_empty(), "{route:?}");
        assert!(tail(&store).await.queued_inputs.inputs.is_empty());
    }
}

/// A drain keeps the mark of what a client sent only until its steer's
/// outcome is recorded, whatever the outcome.
#[tokio::test]
async fn an_answered_drain_leaves_no_mark_of_what_a_client_sent() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("answered-drain.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let input = queued_input(1);
    let route = dure_app::AgentQueuedInputRouteV1::Sent;
    store.queue_agent_input(&input, None, route).await.unwrap();
    store
        .prepare_queued_agent_steer(&input.interaction_session_id, &input.runtime, 200)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(sent_marks(&store).await, 1);
    store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            state: AgentTurnEffectStateV1::Accepted,
            provider_receipt: Some(json!({"accepted": true})),
            ..left_unconfirmed(&input)
        })
        .await
        .unwrap();
    assert_eq!(sent_marks(&store).await, 0);
    assert!(said_unconfirmed(&store).await.is_empty());
}

/// Whoever gave a message to the running turn directly waits for the answer
/// and is told there. The conversation says nothing more.
#[tokio::test]
async fn a_direct_steer_left_unconfirmed_adds_no_row() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("unconfirmed-steer.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let steer = AgentStartTurnIntentV1 {
        turn_id: start_turn().turn_id,
        ..queued_input(1)
    };
    store
        .record_agent_steer_intent_from(&steer, Some(dure_app::AgentInputOriginV1::Person), None)
        .await
        .unwrap();
    store
        .complete_agent_turn_effect(&left_unconfirmed(&steer))
        .await
        .unwrap();
    assert!(said_unconfirmed(&store).await.is_empty());
}

/// Input that leaves the queue any other way loses the mark of what a client
/// sent in that write: one that is withdrawn, and one that begins a turn of
/// its own.
#[tokio::test]
async fn a_sent_input_that_is_withdrawn_or_begins_a_turn_leaves_no_mark() {
    let route = dure_app::AgentQueuedInputRouteV1::Sent;
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("withdrawn-sent.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let input = queued_input(1);
    store.queue_agent_input(&input, None, route).await.unwrap();
    assert_eq!(sent_marks(&store).await, 1);
    let withdrawn = dure_app::AgentCancelQueuedTurnV1 {
        schema_version: 1,
        interaction_session_id: input.interaction_session_id.clone(),
        client_message_id: input.client_message_id.clone(),
        notice_revision: None,
    };
    store
        .cancel_queued_agent_turn(&withdrawn, 200)
        .await
        .unwrap();
    assert_eq!(sent_marks(&store).await, 0);

    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("started-sent.sqlite")).await;
    let input = queued_input(1);
    store.queue_agent_input(&input, None, route).await.unwrap();
    assert_eq!(sent_marks(&store).await, 1);
    let started = store
        .prepare_queued_agent_turn(&input.interaction_session_id, &input.runtime, 200)
        .await
        .unwrap();
    assert!(started.is_some());
    assert_eq!(sent_marks(&store).await, 0);
}

/// The claim says whether someone sent the input it took, so that its caller
/// knows what an unanswered steer of it is: the person's own and what a
/// client sent are someone's, the backend's own delivery is not.
#[tokio::test]
async fn a_claimed_drain_says_whether_someone_sent_it() {
    use dure_app::AgentQueuedInputRouteV1::{Backend, Sent};
    let person = Some(dure_app::AgentInputOriginV1::Person);
    let from = dure_app::AgentNoticeSenderV1 {
        label: "build agent".into(),
        remote: None,
    };
    let notice = dure_app::AgentNoticeV1::remote_message(from);
    for (origin, route, sent) in [
        (person, Sent, true),
        (None, Sent, true),
        (person, Backend(None), true),
        (None, Backend(None), false),
        (None, Backend(Some(&notice)), false),
    ] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("claimed-drain.sqlite")).await;
        store
            .record_agent_turn_intent(&start_turn(), None)
            .await
            .unwrap();
        let input = queued_input(1);
        store
            .queue_agent_input(&input, origin, route)
            .await
            .unwrap();
        let claimed = store
            .claim_queued_agent_steer(&input.interaction_session_id, &input.runtime, 200)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            claimed.effect.intent.client_message_id,
            input.client_message_id
        );
        assert_eq!(claimed.sent, sent, "{origin:?} {route:?}");
    }
}

#[tokio::test]
async fn recovery_settles_queued_steers_by_sender() {
    use dure_app::AgentQueuedInputRouteV1::{Backend, Sent};
    for (origin, route, sent) in [
        (None, Backend(None), false),
        (None, Sent, true),
        (
            Some(dure_app::AgentInputOriginV1::Person),
            Backend(None),
            true,
        ),
    ] {
        for (replace, cloud) in [(false, false), (false, true), (true, false)] {
            let root = TempDir::new().unwrap();
            let store = provision(&root.path().join("recovery.sqlite")).await;
            store
                .record_agent_turn_intent(&start_turn(), None)
                .await
                .unwrap();
            let input = queued_input(1);
            store
                .queue_agent_input(&input, origin, route)
                .await
                .unwrap();
            let prepared = store
                .prepare_queued_agent_steer(&input.interaction_session_id, &input.runtime, 200)
                .await
                .unwrap()
                .unwrap();
            // A previous backend could mark even a client's drain as background.
            sqlx::query("UPDATE agent_turn_effects SET provider_receipt_json = json_object('owner', 'previous', 'background', ?2) WHERE client_message_id = ?1")
                .bind(input.client_message_id.as_str()).bind(origin.is_none())
                .execute(&store.pool).await.unwrap();
            let binding = if replace {
                store
                    .replace_agent_interaction_runtime(&replacement(1, 2, 1, 210))
                    .await
                    .unwrap()
            } else {
                interaction_binding()
            };
            for _ in 0..2 {
                store
                    .recover_agent_turn_effects(&binding, 220, cloud)
                    .await
                    .unwrap();
                let effect = store
                    .agent_input_effect(&input.interaction_session_id, &input.client_message_id)
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(effect.timeline_cursor, prepared.timeline_cursor);
                assert_eq!(
                    effect.state,
                    if sent || cloud {
                        AgentTurnEffectStateV1::Uncertain
                    } else {
                        AgentTurnEffectStateV1::Failed
                    }
                );
                assert_eq!(
                    dure_app::agent_input_is_unconfirmed(effect.provider_receipt.as_ref()),
                    sent || cloud
                );
                assert_eq!(
                    tail(&store).await.queued_inputs.inputs.len(),
                    usize::from(!sent && !cloud)
                );
                let lines = said_unconfirmed(&store).await;
                assert_eq!(lines.len(), usize::from(sent));
                if sent {
                    assert_eq!(lines[0].0, input.client_message_id.as_str());
                    assert_eq!(lines[0].1, start_turn().turn_id.as_str());
                }
                assert_eq!(sent_marks(&store).await, 0);
            }
        }
    }
}

// v0.3.84 consumed the client mark at claim time and wrote no owner.
async fn recover_legacy_drain(replace: bool, cloud: bool) {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("legacy.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let input = queued_input(1);
    let session = &input.interaction_session_id;
    store
        .queue_agent_input(&input, None, dure_app::AgentQueuedInputRouteV1::Sent)
        .await
        .unwrap();
    let claim = store
        .claim_queued_agent_steer(session, &input.runtime, 200)
        .await
        .unwrap()
        .unwrap();
    assert!(claim.sent);
    sqlx::query("DELETE FROM agent_sent_inputs")
        .execute(&store.pool)
        .await
        .unwrap();
    let changed = sqlx::query(
        "UPDATE agent_turn_effects SET provider_receipt_json = NULL
        WHERE client_message_id = ?1 AND state = 'prepared' AND EXISTS
        (SELECT 1 FROM agent_queued_turns WHERE client_message_id = ?1 AND state = 'dispatched')",
    )
    .bind(input.client_message_id.as_str())
    .execute(&store.pool)
    .await
    .unwrap();
    assert_eq!(changed.rows_affected(), 1);
    assert_eq!(sent_marks(&store).await, 0);
    let binding = if replace {
        store
            .replace_agent_interaction_runtime(&replacement(1, 2, 1, 210))
            .await
            .unwrap()
    } else {
        interaction_binding()
    };
    for _ in 0..2 {
        store
            .recover_agent_turn_effects(&binding, 220, cloud)
            .await
            .unwrap();
        let effect = store
            .agent_input_effect(session, &input.client_message_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(effect.state, AgentTurnEffectStateV1::Uncertain);
        assert!(dure_app::agent_input_is_unconfirmed(
            effect.provider_receipt.as_ref()
        ));
        assert!(tail(&store).await.queued_inputs.inputs.is_empty());
        assert_eq!(said_unconfirmed(&store).await.len(), 1);
        assert_eq!(sent_marks(&store).await, 0);
    }
}

#[tokio::test]
async fn legacy_drain_on_attach() {
    recover_legacy_drain(false, false).await;
}

#[tokio::test]
async fn legacy_drain_on_replacement() {
    recover_legacy_drain(true, false).await;
}

#[tokio::test]
async fn legacy_drain_on_claude_cloud() {
    recover_legacy_drain(false, true).await;
}
