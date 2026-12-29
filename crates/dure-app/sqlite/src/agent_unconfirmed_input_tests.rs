use super::*;
use dure_app::{AgentCompleteTurnEffectV1, AgentSpawnJournalStore as _};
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

fn accept_event(
    sequence: i64,
    runtime: AgentProviderRuntimeFenceV1,
    client_message_id: &AgentClientMessageIdV1,
    accepted_at_ms: i64,
) -> dure_app::AgentProviderEventCommitV1 {
    dure_app::AgentProviderEventCommitV1 {
        schema_version: 1,
        interaction_session_id: interaction_binding().interaction_session_id,
        event: dure_app::AgentProviderEventIdentityV1 { runtime, sequence },
        source_fingerprint: format!("accept-{sequence}-{}", client_message_id.as_str()),
        mutations: vec![dure_app::AgentTimelineMutationV1::AcceptInput {
            client_message_id: client_message_id.clone(),
            accepted_at_ms,
        }],
        recorded_at_ms: accepted_at_ms,
    }
}

/// The sender read a refused steer, but the provider's acceptance can be
/// committed before the sender writes the fallback under its second ID. Only
/// an accepted original stops the second copy (#5208).
#[tokio::test]
async fn an_accepted_original_rejects_a_late_queued_copy() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("late-queue.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    for (index, route) in [
        (1, dure_app::AgentQueuedInputRouteV1::Sent),
        (2, dure_app::AgentQueuedInputRouteV1::Backend(None)),
    ] {
        let steer = AgentStartTurnIntentV1 {
            turn_id: start_turn().turn_id,
            ..queued_input(index)
        };
        store
            .record_agent_steer_intent_from(&steer, None, None)
            .await
            .unwrap();
        let mut outcome = left_unconfirmed(&steer);
        outcome.provider_receipt = Some(json!({"errorCode": "turn_not_running"}));
        store.complete_agent_turn_effect(&outcome).await.unwrap();
        store
            .apply_agent_provider_event(&accept_event(
                index as u64,
                steer.runtime.clone(),
                &steer.client_message_id,
                210 + index as i64,
            ))
            .await
            .unwrap();
        let effect = store
            .agent_input_effect(&steer.interaction_session_id, &steer.client_message_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(effect.state, AgentTurnEffectStateV1::Accepted);
        assert_eq!(
            effect.provider_receipt.unwrap()["acceptedEventSequence"],
            index
        );
        let id = dure_app::refused_steer_queue_id(steer.client_message_id.as_str());
        let retry = AgentStartTurnIntentV1 {
            turn_id: AgentTurnIdV1::new(&id).unwrap(),
            client_message_id: AgentClientMessageIdV1::new(&id).unwrap(),
            ..steer
        };
        assert!(
            store.queue_agent_input(&retry, None, route).await.is_err(),
            "an accepted original must reject a late second copy"
        );
        assert!(
            store
                .claim_queued_agent_steer(&retry.interaction_session_id, &retry.runtime, 220)
                .await
                .unwrap()
                .is_none()
        );
    }
    assert!(tail(&store).await.queued_inputs.inputs.is_empty());
}

/// An old queued retry whose original steer got no answer stays in the queue
/// across recovery/replacement rather than being silently taken out (#5208).
#[tokio::test]
async fn an_old_unanswered_queued_copy_stays_queued_after_recovery() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("old-unanswered.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    for (index, receipt) in [
        (1, None),
        (
            2,
            Some(json!({"errorCode": dure_app::AGENT_STEER_UNANSWERED_ERROR_CODE})),
        ),
    ] {
        let steer = AgentStartTurnIntentV1 {
            turn_id: start_turn().turn_id,
            ..queued_input(index)
        };
        store
            .record_agent_steer_intent_from(&steer, None, None)
            .await
            .unwrap();
        store
            .complete_agent_turn_effect(&AgentTurnEffectReceiptV1 {
                schema_version: 1,
                intent: steer.clone(),
                state: AgentTurnEffectStateV1::Failed,
                provider_turn_id: None,
                provider_receipt: receipt,
                updated_at_ms: 205 + index as i64,
            })
            .await
            .unwrap();
        let id = dure_app::refused_steer_queue_id(steer.client_message_id.as_str());
        let retry = AgentStartTurnIntentV1 {
            turn_id: AgentTurnIdV1::new(&id).unwrap(),
            client_message_id: AgentClientMessageIdV1::new(&id).unwrap(),
            ..steer
        };
        store
            .queue_agent_input(
                &retry,
                None,
                dure_app::AgentQueuedInputRouteV1::Backend(None),
            )
            .await
            .unwrap();
    }
    store
        .recover_agent_turn_effects(&interaction_binding(), 230, false)
        .await
        .unwrap();
    let queued = tail(&store).await.queued_inputs.inputs;
    assert_eq!(queued.len(), 2);
}

#[tokio::test]
async fn accept_input_settles_unconfirmed_drain_and_hides_line() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("accept-drain.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let input = queued_input(1);
    let session = &input.interaction_session_id;
    let agent = &interaction_binding().agent_id;
    store
        .queue_agent_input(
            &input,
            Some(dure_app::AgentInputOriginV1::Person),
            dure_app::AgentQueuedInputRouteV1::Sent,
        )
        .await
        .unwrap();
    let claim = store
        .claim_queued_agent_steer(session, &input.runtime, 200)
        .await
        .unwrap()
        .unwrap();
    assert!(claim.sent);
    store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: session.clone(),
            runtime: input.runtime.clone(),
            client_message_id: input.client_message_id.clone(),
            state: AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(json!({
                "errorCode": dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE
            })),
            updated_at_ms: 201,
        })
        .await
        .unwrap();
    assert_eq!(said_unconfirmed(&store).await.len(), 1);
    let before = tail(&store).await;
    let err_seq = before
        .rows
        .iter()
        .find(|row| {
            matches!(&row.item.body, AgentTimelineItemBodyV1::Error { code, .. }
                if code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
        })
        .unwrap()
        .cursor
        .sequence;

    // Provider event confirms acceptance on the same runtime.
    let event = accept_event(1, input.runtime.clone(), &input.client_message_id, 210);
    let receipt = store.apply_agent_provider_event(&event).await.unwrap();
    assert!(!receipt.duplicate);
    assert!(receipt.timeline_changed);

    let effect = store
        .agent_input_effect(session, &input.client_message_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(effect.state, AgentTurnEffectStateV1::Accepted);
    assert_eq!(
        effect.provider_receipt,
        Some(json!({
            "acceptedEventSequence": 1,
            "clientMessageId": input.client_message_id.as_str(),
        }))
    );
    assert!(!dure_app::agent_input_is_unconfirmed(
        effect.provider_receipt.as_ref()
    ));
    assert_eq!(
        store
            .agent_input_taken(agent, &input.client_message_id)
            .await
            .unwrap(),
        Some(true)
    );
    assert!(
        !store
            .agent_input_withdrawn(agent, &input.client_message_id)
            .await
            .unwrap()
    );
    // Unconfirmed line is gone, cursor is preserved as confirmed evidence,
    // and a confirmation row was appended for live `after` readers.
    assert!(said_unconfirmed(&store).await.is_empty());
    let after = tail(&store).await;
    let projected = after
        .rows
        .iter()
        .find(|row| row.cursor.sequence == err_seq)
        .unwrap();
    assert!(matches!(
        &projected.item.body,
        AgentTimelineItemBodyV1::ProviderEvidence { namespace, kind, value }
            if namespace == "dure.delivery"
                && kind == "confirmed"
                && value["clientMessageId"] == input.client_message_id.as_str()
    ));
    let delta = store
        .read_agent_timeline(&AgentTimelineReadRequestV1 {
            schema_version: 1,
            interaction_session_id: session.clone(),
            direction: AgentTimelineReadDirectionV1::After,
            cursor: Some(before.final_cursor),
            limit: 20,
        })
        .await
        .unwrap();
    let AgentTimelineReadV1::Page { page: delta } = delta else {
        panic!("expected delta page");
    };
    assert!(delta.rows.iter().any(|row| {
        row.item.client_message_id.as_ref() == Some(&input.client_message_id)
            && matches!(
                &row.item.body,
                AgentTimelineItemBodyV1::ProviderEvidence { namespace, kind, .. }
                    if namespace == "dure.delivery" && kind == "confirmed"
            )
    }));

    // Replay is idempotent; unknown IDs and already-accepted IDs are no-ops.
    let replay = store.apply_agent_provider_event(&event).await.unwrap();
    assert!(replay.duplicate);
    assert!(!replay.timeline_changed);
    let unknown = AgentClientMessageIdV1::new("never-sent").unwrap();
    let noop = store
        .apply_agent_provider_event(&accept_event(2, input.runtime.clone(), &unknown, 220))
        .await
        .unwrap();
    assert!(!noop.timeline_changed);
    let already = store
        .apply_agent_provider_event(&accept_event(
            3,
            input.runtime.clone(),
            &input.client_message_id,
            230,
        ))
        .await
        .unwrap();
    assert!(!already.timeline_changed);

    // Bounded primary-key range scan for HAD_UNCONFIRMED_ROW_SQL (#4301).
    let plan = sqlx::query(sqlx::AssertSqlSafe(format!(
        "EXPLAIN QUERY PLAN {}",
        crate::agent_timeline::HAD_UNCONFIRMED_ROW_SQL
    )))
    .bind(session.as_str())
    .bind(interaction_binding().timeline_epoch.as_str())
    .bind(1_i64)
    .bind(input.client_message_id.as_str())
    .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
    .fetch_all(&store.pool)
    .await
    .unwrap();
    let details: Vec<String> = plan.iter().map(|row| row.get("detail")).collect();
    assert!(
        details.iter().any(|line| {
            line.contains("SEARCH agent_timeline_rows USING")
                && line.contains("interaction_session_id=? AND timeline_epoch=? AND sequence>?")
        }),
        "{details:?}"
    );
}

#[tokio::test]
async fn accept_input_takes_back_waiting_fallback_and_restores_notices() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("accept-fallback.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();

    // 1. Remote message notice (Dure's own input) whose steer got no answer.
    let remote = dure_app::AgentNoticeV1::remote_message(dure_app::AgentNoticeSenderV1 {
        label: "build agent".into(),
        remote: None,
    });
    let remote_input = queued_input(1);
    let session = &remote_input.interaction_session_id;
    store
        .queue_agent_input(
            &remote_input,
            None,
            dure_app::AgentQueuedInputRouteV1::Backend(Some(&remote)),
        )
        .await
        .unwrap();
    let claim = store
        .claim_queued_agent_steer(session, &remote_input.runtime, 200)
        .await
        .unwrap()
        .unwrap();
    assert!(!claim.sent);
    store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: session.clone(),
            runtime: remote_input.runtime.clone(),
            client_message_id: remote_input.client_message_id.clone(),
            state: AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(json!({ "errorCode": "steer_unanswered" })),
            updated_at_ms: 201,
        })
        .await
        .unwrap();
    let fallback_id = AgentClientMessageIdV1::new(dure_app::refused_steer_queue_id(
        remote_input.client_message_id.as_str(),
    ))
    .unwrap();
    assert_eq!(
        tail(&store)
            .await
            .queued_inputs
            .inputs
            .iter()
            .map(|i| i.client_message_id.clone())
            .collect::<Vec<_>>(),
        vec![fallback_id.clone()]
    );

    // 2. Child results notice whose steer got no answer.
    let child_id = AgentClientMessageIdV1::new("child-results-1").unwrap();
    let child_fallback =
        AgentClientMessageIdV1::new(dure_app::refused_steer_queue_id(child_id.as_str())).unwrap();
    let child_part =
        super::super::child_result_notices::notice("work-child-1", Some("child-results-1"));
    store.put_child_result_notices(&[child_part]).await.unwrap();
    let child_intent = AgentStartTurnIntentV1 {
        client_message_id: child_id.clone(),
        turn_id: AgentTurnIdV1::new("turn-child-1").unwrap(),
        ..queued_input(2)
    };
    store
        .queue_agent_input(
            &child_intent,
            None,
            dure_app::AgentQueuedInputRouteV1::Backend(None),
        )
        .await
        .unwrap();
    store
        .claim_queued_agent_steer(session, &child_intent.runtime, 205)
        .await
        .unwrap()
        .unwrap();
    store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: session.clone(),
            runtime: child_intent.runtime.clone(),
            client_message_id: child_id.clone(),
            state: AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(json!({ "errorCode": "steer_unanswered" })),
            updated_at_ms: 206,
        })
        .await
        .unwrap();
    // Before settlement, child_result_notices points heardPart.inputId to fallback.
    let before_child = store.child_result_notices(session).await.unwrap();
    assert_eq!(
        before_child[0].heard_part.as_ref().unwrap().input_id,
        child_fallback
    );

    // Now the host's events confirm both inputs!
    let r1 = store
        .apply_agent_provider_event(&accept_event(
            1,
            remote_input.runtime.clone(),
            &remote_input.client_message_id,
            210,
        ))
        .await
        .unwrap();
    assert!(r1.timeline_changed);
    let r2 = store
        .apply_agent_provider_event(&accept_event(
            2,
            child_intent.runtime.clone(),
            &child_id,
            211,
        ))
        .await
        .unwrap();
    assert!(r2.timeline_changed);

    // Both fallbacks are gone from the queue and notices are restored.
    let page = tail(&store).await;
    assert!(page.queued_inputs.inputs.is_empty());
    assert!(store.agents_with_queued_turns().await.unwrap().is_empty());
    assert!(page.rows.iter().any(|row| {
        row.item.client_message_id.as_ref() == Some(&remote_input.client_message_id)
            && matches!(&row.item.body, AgentTimelineItemBodyV1::Notice { notice, .. } if notice == &remote)
    }));
    // Fallback QueuedInput rows are projected as confirmed evidence so
    // `input_shown_once` keeps the original notices visible.
    let shown = dure_app::input_shown_once(
        page.rows.iter(),
        page.queued_inputs
            .inputs
            .iter()
            .map(|i| &i.client_message_id),
    );
    let remote_row = page
        .rows
        .iter()
        .find(|row| {
            row.item.client_message_id.as_ref() == Some(&remote_input.client_message_id)
                && matches!(&row.item.body, AgentTimelineItemBodyV1::Notice { .. })
        })
        .unwrap();
    assert!(!shown.leaves_out(remote_row));
    assert!(page.rows.iter().any(|row| {
        row.item.client_message_id.as_ref() == Some(&fallback_id)
            && matches!(
                &row.item.body,
                AgentTimelineItemBodyV1::ProviderEvidence { namespace, kind, .. }
                    if namespace == "dure.delivery" && kind == "confirmed"
            )
    }));
    // child_result_notices heardPart.inputId is restored to original `child_id`.
    let after_child = store.child_result_notices(session).await.unwrap();
    assert_eq!(
        after_child[0].heard_part.as_ref().unwrap().input_id,
        child_id
    );
    // And unhearing `child_id` works if the turn is later stopped.
    let unheard = store
        .unhear_child_result_notices(session, &[child_id])
        .await
        .unwrap();
    assert_eq!(unheard.len(), 1);
    assert!(unheard[0].pending.is_some());
}

#[tokio::test]
async fn accept_input_leaves_already_dispatched_fallback_alone() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("accept-dispatched-fallback.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let input = queued_input(1);
    let session = &input.interaction_session_id;
    store
        .queue_agent_input(
            &input,
            None,
            dure_app::AgentQueuedInputRouteV1::Backend(None),
        )
        .await
        .unwrap();
    store
        .claim_queued_agent_steer(session, &input.runtime, 200)
        .await
        .unwrap()
        .unwrap();
    store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: session.clone(),
            runtime: input.runtime.clone(),
            client_message_id: input.client_message_id.clone(),
            state: AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(json!({ "errorCode": "steer_unanswered" })),
            updated_at_ms: 201,
        })
        .await
        .unwrap();
    // End the turn and dispatch the fallback copy into a new turn.
    store
        .apply_agent_provider_event(&dure_app::AgentProviderEventCommitV1 {
            schema_version: 1,
            interaction_session_id: session.clone(),
            event: dure_app::AgentProviderEventIdentityV1 {
                runtime: input.runtime.clone(),
                sequence: 1,
            },
            source_fingerprint: "turn-done-1".into(),
            mutations: vec![dure_app::AgentTimelineMutationV1::Append {
                item: dure_app::AgentTimelineItemDraftV1 {
                    item_id: dure_app::AgentTimelineItemIdV1::new("done-1").unwrap(),
                    turn_id: Some(start_turn().turn_id),
                    client_message_id: Some(start_turn().client_message_id),
                    provider_message_id: None,
                    body: AgentTimelineItemBodyV1::Lifecycle {
                        state: dure_app::AgentTimelineLifecycleStateV1::TurnCompleted,
                        detail: None,
                    },
                    created_at_ms: 202,
                },
            }],
            recorded_at_ms: 202,
        })
        .await
        .unwrap();
    let dispatched = store
        .prepare_queued_agent_turn(session, &input.runtime, 203)
        .await
        .unwrap()
        .unwrap();
    let fallback_id = AgentClientMessageIdV1::new(dure_app::refused_steer_queue_id(
        input.client_message_id.as_str(),
    ))
    .unwrap();
    assert_eq!(dispatched.intent.client_message_id, fallback_id);

    // Late AcceptInput marks original accepted without deleting the dispatched copy.
    store
        .apply_agent_provider_event(&accept_event(
            2,
            input.runtime.clone(),
            &input.client_message_id,
            210,
        ))
        .await
        .unwrap();
    assert_eq!(
        store
            .agent_input_effect(session, &input.client_message_id)
            .await
            .unwrap()
            .unwrap()
            .state,
        AgentTurnEffectStateV1::Accepted
    );
    let kept = store
        .inspect_agent_input(session, &fallback_id)
        .await
        .unwrap();
    assert!(matches!(
        kept,
        Some(dure_app::AgentInputReceiptV1::Queued { receipt })
            if receipt.state == dure_app::AgentQueuedTurnStateV1::Dispatched
    ));
}

#[tokio::test]
async fn accept_input_settles_prepared_before_rpc_completion_without_conflict() {
    for (name, second_state, second_receipt, expect_conflict) in [
        (
            "exact-accepted",
            AgentTurnEffectStateV1::Accepted,
            Some(json!({ "acceptedEventSequence": 1, "clientMessageId": "steer-race-1" })),
            false,
        ),
        (
            "other-accepted",
            AgentTurnEffectStateV1::Accepted,
            Some(json!({ "ok": true })),
            false,
        ),
        (
            "unconfirmed-failure",
            AgentTurnEffectStateV1::Failed,
            Some(json!({ "errorCode": dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE })),
            false,
        ),
        (
            "unanswered-failure",
            AgentTurnEffectStateV1::Failed,
            Some(json!({ "errorCode": "steer_unanswered" })),
            false,
        ),
        (
            "other-failure-still-conflicts",
            AgentTurnEffectStateV1::Failed,
            Some(json!({ "errorCode": "provider_failed" })),
            true,
        ),
    ] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join(format!("{name}.sqlite"))).await;
        store
            .record_agent_turn_intent(&start_turn(), None)
            .await
            .unwrap();
        let steer = AgentStartTurnIntentV1 {
            client_message_id: AgentClientMessageIdV1::new("steer-race-1").unwrap(),
            turn_id: start_turn().turn_id,
            ..queued_input(1)
        };
        store
            .record_agent_steer_intent(&steer, Some(dure_app::AgentInputOriginV1::Person))
            .await
            .unwrap();
        // Provider event arrives BEFORE RPC completes.
        let committed = store
            .apply_agent_provider_event(&accept_event(
                1,
                steer.runtime.clone(),
                &steer.client_message_id,
                210,
            ))
            .await
            .unwrap();
        assert!(committed.timeline_changed, "{name}");

        let result = store
            .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
                schema_version: 1,
                interaction_session_id: steer.interaction_session_id.clone(),
                runtime: steer.runtime.clone(),
                client_message_id: steer.client_message_id.clone(),
                state: second_state,
                provider_receipt: second_receipt,
                updated_at_ms: 211,
            })
            .await;
        if expect_conflict {
            assert!(
                matches!(result, Err(DomainStoreErrorV1::IdempotencyConflict { .. })),
                "{name}: {result:?}"
            );
        } else {
            let receipt = result.expect(name);
            assert_eq!(receipt.state, AgentTurnEffectStateV1::Accepted, "{name}");
            assert!(said_unconfirmed(&store).await.is_empty(), "{name}");
            assert!(tail(&store).await.queued_inputs.inputs.is_empty(), "{name}");
        }
    }
}

/// An unanswered completion reads as accepted only for the input, runtime and
/// acceptance of the provider's own event (#4797).
#[tokio::test]
async fn an_unanswered_completion_of_anything_else_still_conflicts() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("unanswered-elsewhere.sqlite")).await;
    let start = start_turn();
    store.record_agent_turn_intent(&start, None).await.unwrap();
    let steer = AgentStartTurnIntentV1 {
        turn_id: start.turn_id.clone(),
        ..queued_input(1)
    };
    store
        .record_agent_steer_intent(&steer, Some(dure_app::AgentInputOriginV1::Person))
        .await
        .unwrap();
    let completion =
        |input: &AgentStartTurnIntentV1, state, provider_receipt| AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: input.interaction_session_id.clone(),
            runtime: input.runtime.clone(),
            client_message_id: input.client_message_id.clone(),
            state,
            provider_receipt: Some(provider_receipt),
            updated_at_ms: 220,
        };
    store
        .apply_agent_provider_event(&accept_event(
            1,
            steer.runtime.clone(),
            &steer.client_message_id,
            210,
        ))
        .await
        .unwrap();
    // The start was accepted by a reply that names no event of its provider.
    let replied = store
        .complete_agent_turn_effect(&completion(
            &start,
            AgentTurnEffectStateV1::Accepted,
            json!({ "ok": true }),
        ))
        .await
        .unwrap();

    for code in [
        dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE,
        "steer_unanswered",
    ] {
        let unanswered = |input: &AgentStartTurnIntentV1| {
            completion(
                input,
                AgentTurnEffectStateV1::Failed,
                json!({ "errorCode": code }),
            )
        };
        let other_acceptance = store.complete_agent_turn_effect(&unanswered(&start)).await;
        assert!(
            matches!(
                other_acceptance,
                Err(DomainStoreErrorV1::IdempotencyConflict { .. })
            ),
            "{code}: {other_acceptance:?}"
        );
        let other_key = store
            .complete_agent_turn_effect(&unanswered(&queued_input(2)))
            .await;
        assert!(
            matches!(other_key, Err(DomainStoreErrorV1::NotFound { .. })),
            "{code}: {other_key:?}"
        );
        let mut elsewhere = unanswered(&steer);
        elsewhere.runtime.provider_epoch = "another-epoch".into();
        let other_runtime = store.complete_agent_turn_effect(&elsewhere).await;
        assert!(
            matches!(
                other_runtime,
                Err(DomainStoreErrorV1::IdentityConflict { .. })
            ),
            "{code}: {other_runtime:?}"
        );
    }
    let kept = store
        .agent_input_effect(&start.interaction_session_id, &start.client_message_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(kept.provider_receipt, replied.provider_receipt);
}

#[tokio::test]
async fn accept_input_settles_uncertain_drain_left_by_recovery() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("accept-recovered.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let input = queued_input(1);
    let session = &input.interaction_session_id;
    store
        .queue_agent_input(
            &input,
            Some(dure_app::AgentInputOriginV1::Person),
            dure_app::AgentQueuedInputRouteV1::Sent,
        )
        .await
        .unwrap();
    store
        .claim_queued_agent_steer(session, &input.runtime, 200)
        .await
        .unwrap()
        .unwrap();
    // Simulate a previous backend process leaving it prepared.
    sqlx::query(
        "UPDATE agent_turn_effects SET provider_receipt_json = json_object('owner', 'previous') \
         WHERE client_message_id = ?1",
    )
    .bind(input.client_message_id.as_str())
    .execute(&store.pool)
    .await
    .unwrap();
    store
        .recover_agent_turn_effects(&interaction_binding(), 210, false)
        .await
        .unwrap();
    assert_eq!(
        store
            .agent_input_effect(session, &input.client_message_id)
            .await
            .unwrap()
            .unwrap()
            .state,
        AgentTurnEffectStateV1::Uncertain
    );
    assert_eq!(said_unconfirmed(&store).await.len(), 1);

    // Host's user_message_accepted settles it and clears the line.
    let receipt = store
        .apply_agent_provider_event(&accept_event(
            1,
            input.runtime.clone(),
            &input.client_message_id,
            220,
        ))
        .await
        .unwrap();
    assert!(receipt.timeline_changed);
    assert_eq!(
        store
            .agent_input_effect(session, &input.client_message_id)
            .await
            .unwrap()
            .unwrap()
            .state,
        AgentTurnEffectStateV1::Accepted
    );
    assert!(said_unconfirmed(&store).await.is_empty());
}

#[tokio::test]
async fn accept_input_followed_by_cut_turn_requeues_unread_input_cleanly() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("accept-then-cut.sqlite")).await;
    let first = start_turn();
    store.record_agent_turn_intent(&first, None).await.unwrap();
    store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: first.interaction_session_id.clone(),
            runtime: first.runtime.clone(),
            client_message_id: first.client_message_id.clone(),
            state: AgentTurnEffectStateV1::Accepted,
            provider_receipt: Some(json!({ "ok": true })),
            updated_at_ms: 150,
        })
        .await
        .unwrap();
    let input = queued_input(1);
    let session = &input.interaction_session_id;
    store
        .queue_agent_input(
            &input,
            None,
            dure_app::AgentQueuedInputRouteV1::Backend(None),
        )
        .await
        .unwrap();
    store
        .claim_queued_agent_steer(session, &input.runtime, 200)
        .await
        .unwrap()
        .unwrap();
    store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: session.clone(),
            runtime: input.runtime.clone(),
            client_message_id: input.client_message_id.clone(),
            state: AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(json!({ "errorCode": "steer_unanswered" })),
            updated_at_ms: 201,
        })
        .await
        .unwrap();
    // Host confirms acceptance -> fallback taken back.
    store
        .apply_agent_provider_event(&accept_event(
            1,
            input.runtime.clone(),
            &input.client_message_id,
            210,
        ))
        .await
        .unwrap();
    assert!(tail(&store).await.queued_inputs.inputs.is_empty());

    // Later the provider process exits without reading either message and the
    // runtime is replaced -> both unread messages are queued again cleanly.
    store
        .apply_agent_provider_event(&dure_app::AgentProviderEventCommitV1 {
            schema_version: 1,
            interaction_session_id: session.clone(),
            event: dure_app::AgentProviderEventIdentityV1 {
                runtime: input.runtime.clone(),
                sequence: 2,
            },
            source_fingerprint: "exited-sigkill".into(),
            mutations: vec![dure_app::AgentTimelineMutationV1::Append {
                item: dure_app::AgentTimelineItemDraftV1 {
                    item_id: dure_app::AgentTimelineItemIdV1::new("exit-1").unwrap(),
                    turn_id: None,
                    client_message_id: None,
                    provider_message_id: None,
                    body: AgentTimelineItemBodyV1::Lifecycle {
                        state: dure_app::AgentTimelineLifecycleStateV1::SessionExited,
                        detail: Some(r#"{"code":null,"signal":"SIGKILL"}"#.into()),
                    },
                    created_at_ms: 220,
                },
            }],
            recorded_at_ms: 220,
        })
        .await
        .unwrap();
    store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 230))
        .await
        .unwrap();
    let page = tail(&store).await;
    let fallback_id = AgentClientMessageIdV1::new(dure_app::refused_steer_queue_id(
        input.client_message_id.as_str(),
    ))
    .unwrap();
    assert!(
        page.queued_inputs
            .inputs
            .iter()
            .any(|i| i.client_message_id == fallback_id),
        "unread input should be queued again after cut turn: {:?}",
        page.queued_inputs.inputs
    );
    // The old pre-cut QueuedInput row stays projected as confirmed evidence so
    // `input_shown_once` treats this as a cut turn rather than a refused steer.
    let shown = dure_app::input_shown_once(
        page.rows.iter(),
        page.queued_inputs
            .inputs
            .iter()
            .map(|i| &i.client_message_id),
    );
    assert!(
        !shown.queued_again.is_empty(),
        "cut turn should still collapse as queued_again: {shown:?}"
    );
}

#[tokio::test]
async fn accept_input_clears_canceled_older_backend_fallback_without_hiding_original() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("accept-canceled-fallback.sqlite")).await;
    let input = seed_old_fallback(&store, None).await;
    let session = &input.interaction_session_id;
    let agent = &interaction_binding().agent_id;
    let fallback_id = AgentClientMessageIdV1::new(dure_app::refused_steer_queue_id(
        input.client_message_id.as_str(),
    ))
    .unwrap();
    // Person withdrew the older backend's erroneous fallback copy.
    store
        .cancel_queued_agent_turn(
            &dure_app::AgentCancelQueuedTurnV1 {
                schema_version: 1,
                interaction_session_id: session.clone(),
                client_message_id: fallback_id.clone(),
                notice_revision: None,
            },
            205,
        )
        .await
        .unwrap();

    // Host later confirms the original input via `user_message_accepted`.
    let receipt = store
        .apply_agent_provider_event(&accept_event(
            1,
            input.runtime.clone(),
            &input.client_message_id,
            210,
        ))
        .await
        .unwrap();
    assert!(receipt.timeline_changed);

    assert_eq!(
        store
            .agent_input_taken(agent, &input.client_message_id)
            .await
            .unwrap(),
        Some(true)
    );
    assert!(
        !store
            .agent_input_withdrawn(agent, &input.client_message_id)
            .await
            .unwrap()
    );
    let page = tail(&store).await;
    assert!(
        !page.rows.iter().any(|row| {
            row.item.client_message_id.as_ref() == Some(&fallback_id)
                && matches!(&row.item.body, AgentTimelineItemBodyV1::QueuedInput { .. })
        }),
        "canceled fallback rows must stay suppressed so they never hide the confirmed original"
    );
    let shown = dure_app::input_shown_once(
        page.rows.iter(),
        page.queued_inputs
            .inputs
            .iter()
            .map(|i| &i.client_message_id),
    );
    let original_row = page
        .rows
        .iter()
        .find(|row| {
            row.item.client_message_id.as_ref() == Some(&input.client_message_id)
                && matches!(
                    &row.item.body,
                    AgentTimelineItemBodyV1::Message {
                        role: dure_app::AgentTimelineMessageRoleV1::User,
                        ..
                    }
                )
        })
        .unwrap();
    assert!(!shown.leaves_out(original_row));
}

/// A start, prepared as the provider's bridge prepares it before it sends.
async fn prepared_start(store: &SqliteDomainStore) -> dure_app::AgentTurnEffectReceiptV1 {
    store
        .record_agent_turn_intent(&start_turn(), Some(dure_app::AgentInputOriginV1::Person))
        .await
        .unwrap()
}

/// What each row of the conversation's newest page is, in order.
async fn read_rows(store: &SqliteDomainStore) -> Vec<String> {
    let said = |body: &AgentTimelineItemBodyV1| match body {
        AgentTimelineItemBodyV1::Lifecycle { state, detail } => {
            format!("{state:?} {}", detail.as_deref().unwrap_or_default())
        }
        AgentTimelineItemBodyV1::Message { markdown, .. } => markdown.clone(),
        AgentTimelineItemBodyV1::Error { code, .. } => code.clone(),
        AgentTimelineItemBodyV1::ProviderEvidence {
            namespace, kind, ..
        } => format!("{namespace} {kind}"),
        other => format!("{other:?}"),
    };
    let rows = tail(store).await.rows.into_iter();
    rows.map(|row| said(&row.item.body).trim().to_owned())
        .collect()
}

const UNCONFIRMED_START: [&str; 4] = [
    "TurnStarted",
    "Hello durable world",
    "agent_conversation_turn_unconfirmed",
    "TurnFailed provider_error",
];

/// Nobody knows whether the provider has a message that began a turn (#4817):
/// the write that closes the turn says so first, under that message, as it
/// does for one that joined a running turn.
#[tokio::test]
async fn a_start_left_unconfirmed_says_so_before_its_turn_closes() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("unconfirmed-start.sqlite")).await;
    let prepared = prepared_start(&store).await;
    // Told twice, as a caller that lost the store's answer tells it.
    for _ in 0..2 {
        let effect = store
            .complete_agent_turn_effect(&left_unconfirmed(&start_turn()))
            .await
            .unwrap();
        assert_eq!(effect.state, AgentTurnEffectStateV1::Failed);
        // The effect names the message's own row, as for any unconfirmed one.
        assert_eq!(effect.timeline_cursor, prepared.timeline_cursor);
    }
    assert_eq!(read_rows(&store).await, UNCONFIRMED_START);
    let page = tail(&store).await;
    let AgentTimelineItemBodyV1::Error { message, .. } = &page.rows[2].item.body else {
        panic!("{:?}", page.rows[2]);
    };
    assert_eq!(message, dure_app::AGENT_INPUT_UNCONFIRMED_WORDS);
    let start = start_turn();
    assert_eq!(page.rows[2].item.turn_id, Some(start.turn_id));
    assert_eq!(
        page.rows[2].item.client_message_id,
        Some(start.client_message_id)
    );
    assert_eq!(page.active_turn, None);
    assert_eq!(
        page.latest_failure.unwrap().item_id,
        page.rows[3].item.item_id
    );
    assert!(page.queued_inputs.inputs.is_empty());
}

/// So it is for a message that waited in the queue and began a turn there.
#[tokio::test]
async fn a_queued_message_whose_turn_was_left_unconfirmed_says_so_once() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("unconfirmed-head.sqlite")).await;
    let input = queued_input(1);
    store
        .queue_agent_input(
            &input,
            Some(dure_app::AgentInputOriginV1::Person),
            dure_app::AgentQueuedInputRouteV1::Backend(None),
        )
        .await
        .unwrap();
    store
        .prepare_queued_agent_turn(&input.interaction_session_id, &input.runtime, 200)
        .await
        .unwrap()
        .unwrap();
    for _ in 0..2 {
        store
            .complete_agent_turn_effect(&left_unconfirmed(&input))
            .await
            .unwrap();
    }
    let said = said_unconfirmed(&store).await;
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(said[0].0, input.client_message_id.as_str());
    let page = tail(&store).await;
    let closing = page.rows.last().unwrap();
    assert_eq!(closing.cursor.sequence, said[0].2 + 1);
    assert!(page.queued_inputs.inputs.is_empty());
}

/// A provider that refused the start has not got the message: that turn
/// closes as it always did.
#[tokio::test]
async fn a_refused_start_closes_without_a_word_on_its_delivery() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("refused-start.sqlite")).await;
    prepared_start(&store).await;
    let effect = store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            provider_receipt: Some(json!({ "errorCode": "query_busy" })),
            ..left_unconfirmed(&start_turn())
        })
        .await
        .unwrap();
    assert_eq!(
        read_rows(&store).await,
        [
            "TurnStarted",
            "Hello durable world",
            "TurnFailed provider_error"
        ]
    );
    assert_eq!(
        effect.timeline_cursor,
        tail(&store).await.rows[2].cursor,
        "a refused start's effect names the row that closed it"
    );
}

/// An agent in a cloud says itself what became of its message there.
#[tokio::test]
async fn a_cloud_agents_unconfirmed_start_gets_no_row_of_dures() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("cloud-start.sqlite")).await;
    let plan = dure_app::create_agent_spawn_plan_v1(crate::agent_spawn_tests::spawn_draft(
        "cloud",
        "cloud-key",
        false,
        interaction_binding().agent_id.as_str(),
        dure_app::AgentSpawnWorktreePolicyV1::Cloud {
            environment_id: None,
        },
    ))
    .unwrap();
    store
        .append_agent_spawn_event(&crate::agent_spawn_tests::planned(&plan))
        .await
        .unwrap();
    prepared_start(&store).await;
    store
        .complete_agent_turn_effect(&left_unconfirmed(&start_turn()))
        .await
        .unwrap();
    assert_eq!(
        read_rows(&store).await,
        [
            "TurnStarted",
            "Hello durable world",
            "TurnFailed provider_error"
        ]
    );
}

/// The provider's own event says that it has the message: what was written
/// of the start reads as settled, and its turn is the running one again
/// until the provider ends it. One that then fails, failed.
#[tokio::test]
async fn an_accepted_start_goes_on_as_the_turn_it_was() {
    use dure_app::AgentTimelineLifecycleStateV1::{TurnCompleted, TurnFailed};
    for end in [TurnCompleted, TurnFailed] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("accepted-start.sqlite")).await;
        let start = start_turn();
        prepared_start(&store).await;
        store
            .complete_agent_turn_effect(&left_unconfirmed(&start))
            .await
            .unwrap();
        let shown = tail(&store).await.final_cursor;
        store
            .apply_agent_provider_event(&accept_event(
                1,
                start.runtime.clone(),
                &start.client_message_id,
                210,
            ))
            .await
            .unwrap();
        let went_on = [
            "TurnStarted",
            "Hello durable world",
            "dure.delivery confirmed",
            "dure.delivery confirmed",
            "dure.delivery confirmed",
            "TurnStarted",
        ];
        assert_eq!(read_rows(&store).await, went_on);
        let page = tail(&store).await;
        let active = page.active_turn.unwrap();
        assert_eq!(active.turn_id, start.turn_id);
        assert_eq!(active.client_message_id, start.client_message_id);
        assert_eq!(page.latest_failure, None);
        // A window that only reads on learns it from the new rows.
        let after = read_page(&store, AgentTimelineReadDirectionV1::After, Some(shown), 10).await;
        assert_eq!(after.rows.len(), 2);

        let mut ended = accept_event(2, start.runtime.clone(), &start.client_message_id, 220);
        ended.mutations = vec![provider_row(&start.client_message_id, end.clone(), "ended")];
        store.apply_agent_provider_event(&ended).await.unwrap();
        let page = tail(&store).await;
        assert_eq!(page.active_turn, None);
        let failed = page
            .latest_failure
            .map(|failure| failure.item_id.to_string());
        assert_eq!(failed, (end == TurnFailed).then(|| "ended".to_owned()));
        assert_eq!(read_rows(&store).await[..6], went_on);
    }
}

fn provider_row(
    message: &AgentClientMessageIdV1,
    state: dure_app::AgentTimelineLifecycleStateV1,
    item: &str,
) -> dure_app::AgentTimelineMutationV1 {
    let failed = state == dure_app::AgentTimelineLifecycleStateV1::TurnFailed;
    provider_said(
        message,
        AgentTimelineItemBodyV1::Lifecycle {
            state,
            detail: failed.then(|| "provider_error".into()),
        },
        item,
    )
}

fn provider_said(
    message: &AgentClientMessageIdV1,
    body: AgentTimelineItemBodyV1,
    item: &str,
) -> dure_app::AgentTimelineMutationV1 {
    dure_app::AgentTimelineMutationV1::Append {
        item: dure_app::AgentTimelineItemDraftV1 {
            item_id: dure_app::AgentTimelineItemIdV1::new(item).unwrap(),
            turn_id: Some(start_turn().turn_id),
            client_message_id: Some(message.clone()),
            provider_message_id: None,
            body,
            created_at_ms: 215,
        },
    }
}

/// Another turn began before the event came: that one stays the running turn.
#[tokio::test]
async fn an_accepted_start_leaves_a_later_turn_running() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("accepted-behind.sqlite")).await;
    let start = start_turn();
    prepared_start(&store).await;
    store
        .complete_agent_turn_effect(&left_unconfirmed(&start))
        .await
        .unwrap();
    let next = queued_input(1);
    store.record_agent_turn_intent(&next, None).await.unwrap();
    store
        .apply_agent_provider_event(&accept_event(
            1,
            start.runtime.clone(),
            &start.client_message_id,
            210,
        ))
        .await
        .unwrap();
    let page = tail(&store).await;
    assert_eq!(
        page.active_turn.unwrap().client_message_id,
        next.client_message_id
    );
    assert!(said_unconfirmed(&store).await.is_empty());
}

/// Codex and Pi write what they recorded of a lost start's turn and then that
/// they have its message, also from the runtime that came after. A turn whose
/// end they wrote is not opened again, and nothing but that word confirms a
/// start.
#[tokio::test]
async fn an_acceptance_opens_a_lost_start_only_while_its_provider_ended_nothing() {
    use dure_app::AgentTimelineLifecycleStateV1::{TurnCanceled, TurnCompleted, TurnFailed};
    let answer = AgentTimelineItemBodyV1::Message {
        role: dure_app::AgentTimelineMessageRoleV1::Assistant,
        markdown: "On it.".into(),
    };
    for end in [
        None,
        Some(TurnCompleted),
        Some(TurnCanceled),
        Some(TurnFailed),
    ] {
        for replaced in [false, true] {
            let case = format!("{end:?}, replaced: {replaced}");
            let root = TempDir::new().unwrap();
            let store = provision(&root.path().join("spoken-start.sqlite")).await;
            let start = start_turn();
            prepared_start(&store).await;
            store
                .complete_agent_turn_effect(&left_unconfirmed(&start))
                .await
                .unwrap();
            let mut runtime = start.runtime.clone();
            if replaced {
                runtime = store
                    .replace_agent_interaction_runtime(&replacement(1, 2, 1, 210))
                    .await
                    .unwrap()
                    .runtime;
            }
            let id = &start.client_message_id;
            let mut said = accept_event(1, runtime.clone(), id, 220);
            said.mutations = vec![provider_said(id, answer.clone(), "spoken")];
            said.mutations
                .extend(end.clone().map(|end| provider_row(id, end, "ended")));
            store.apply_agent_provider_event(&said).await.unwrap();
            assert_eq!(said_unconfirmed(&store).await.len(), 1, "{case}");

            for sequence in [2, 3] {
                store
                    .apply_agent_provider_event(&accept_event(sequence, runtime.clone(), id, 230))
                    .await
                    .unwrap();
                assert!(said_unconfirmed(&store).await.is_empty(), "{case}");
                let effect = store
                    .agent_input_effect(&start.interaction_session_id, id)
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(effect.state, AgentTurnEffectStateV1::Accepted);
                let page = tail(&store).await;
                assert_eq!(page.active_turn.is_some(), end.is_none(), "{case}");
                let failed = page
                    .latest_failure
                    .map(|failure| failure.item_id.to_string());
                let ended = (end == Some(TurnFailed)).then(|| "ended".to_owned());
                assert_eq!(failed, ended, "{case}");
            }
        }
    }
}

/// The end of a turn that another one followed tells nothing of the latest
/// turn, whichever way either ended.
#[tokio::test]
async fn an_end_learned_after_a_later_turn_began_is_not_the_latest() {
    use dure_app::AgentTimelineLifecycleStateV1::{TurnCompleted, TurnFailed};
    for late in [TurnFailed, TurnCompleted] {
        for next_end in [None, Some(TurnCompleted), Some(TurnFailed)] {
            let case = format!("{late:?} after {next_end:?}");
            let root = TempDir::new().unwrap();
            let store = provision(&root.path().join("late-end.sqlite")).await;
            let start = start_turn();
            prepared_start(&store).await;
            store
                .complete_agent_turn_effect(&left_unconfirmed(&start))
                .await
                .unwrap();
            let next = queued_input(1);
            store.record_agent_turn_intent(&next, None).await.unwrap();
            if let Some(end) = &next_end {
                let mut ended =
                    accept_event(1, start.runtime.clone(), &next.client_message_id, 210);
                let mut row = provider_row(&next.client_message_id, end.clone(), "next-ended");
                if let dure_app::AgentTimelineMutationV1::Append { item } = &mut row {
                    item.turn_id = Some(next.turn_id.clone());
                }
                ended.mutations = vec![row];
                store.apply_agent_provider_event(&ended).await.unwrap();
            }
            let before = tail(&store).await;
            let id = &start.client_message_id;
            let sequence = if next_end.is_some() { 2 } else { 1 };
            let mut told = accept_event(sequence, start.runtime.clone(), id, 220);
            told.mutations
                .insert(0, provider_row(id, late.clone(), "late-ended"));
            store.apply_agent_provider_event(&told).await.unwrap();
            let page = tail(&store).await;
            assert!(said_unconfirmed(&store).await.is_empty(), "{case}");
            assert_eq!(page.active_turn, before.active_turn, "{case}");
            assert_eq!(page.latest_failure, before.latest_failure, "{case}");
        }
    }
}

/// The turn went on and its runtime was then replaced: the message its
/// provider had acknowledged is not sent again, neither from the queue nor
/// in Dure's notice of the cut.
#[tokio::test]
async fn an_accepted_start_that_is_cut_is_not_given_again() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("accepted-cut.sqlite")).await;
    let start = start_turn();
    prepared_start(&store).await;
    store
        .complete_agent_turn_effect(&left_unconfirmed(&start))
        .await
        .unwrap();
    let mut accepted = accept_event(1, start.runtime.clone(), &start.client_message_id, 210);
    let exit = |detail: &str| dure_app::AgentTimelineMutationV1::Append {
        item: dure_app::AgentTimelineItemDraftV1 {
            item_id: dure_app::AgentTimelineItemIdV1::new("exit").unwrap(),
            turn_id: None,
            client_message_id: None,
            provider_message_id: None,
            body: AgentTimelineItemBodyV1::Lifecycle {
                state: dure_app::AgentTimelineLifecycleStateV1::SessionExited,
                detail: Some(detail.into()),
            },
            created_at_ms: 220,
        },
    };
    accepted
        .mutations
        .push(exit(r#"{"code":null,"signal":"SIGKILL"}"#));
    store.apply_agent_provider_event(&accepted).await.unwrap();
    store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 230))
        .await
        .unwrap();
    let page = tail(&store).await;
    assert!(page.queued_inputs.inputs.is_empty());
    let cut = page.latest_failure.unwrap();
    assert_eq!(
        cut.reason,
        dure_app::AgentTurnFailureReasonV1::RuntimeReplaced
    );
    assert!(dure_app::cut_turn_only_messages(&page.rows, &[], &cut.item_id).is_empty());
    assert!(dure_app::cut_turn_unread_messages(&page.rows, &cut.item_id).is_empty());
}
