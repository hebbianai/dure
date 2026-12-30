use super::*;
use dure_app::{AgentCompleteTurnEffectV1, AgentNoticeV1, AgentTurnEffectReceiptV1};
use sqlx::Row as _;

async fn drained(root: &TempDir) -> (SqliteDomainStore, AgentTurnEffectReceiptV1, AgentNoticeV1) {
    drained_for(root, &["work-5"]).await
}

async fn drained_for(
    root: &TempDir,
    runs: &[&str],
) -> (SqliteDomainStore, AgentTurnEffectReceiptV1, AgentNoticeV1) {
    let store = provision(&root.path().join("child-refused.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let input = queued_notice("child-results-refused", "The child finished.");
    store.enqueue_agent_turn(&input, None).await.unwrap();
    store
        .put_child_result_notices(
            &runs
                .iter()
                .map(|run| notice(run, Some("child-results-refused")))
                .collect::<Vec<_>>(),
        )
        .await
        .unwrap();
    let expected = tail(&store).await.queued_inputs.inputs[0]
        .notice
        .clone()
        .unwrap();
    let prepared = store
        .prepare_queued_agent_steer(&input.interaction_session_id, &input.runtime, 200)
        .await
        .unwrap()
        .unwrap();
    (store, prepared, expected)
}

async fn refuse(store: &SqliteDomainStore, prepared: &AgentTurnEffectReceiptV1) {
    store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: prepared.intent.interaction_session_id.clone(),
            runtime: prepared.intent.runtime.clone(),
            client_message_id: prepared.intent.client_message_id.clone(),
            state: AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(json!({"code": "turn_not_running"})),
            updated_at_ms: 201,
        })
        .await
        .unwrap();
}

fn fallback() -> AgentClientMessageIdV1 {
    AgentClientMessageIdV1::new("child-results-refused-queued").unwrap()
}

async fn finish(store: &SqliteDomainStore) {
    store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![AgentTimelineMutationV1::Append {
                item: AgentTimelineItemDraftV1 {
                    item_id: AgentTimelineItemIdV1::new("finished").unwrap(),
                    turn_id: Some(start_turn().turn_id),
                    client_message_id: Some(start_turn().client_message_id),
                    provider_message_id: None,
                    body: AgentTimelineItemBodyV1::Lifecycle {
                        state: AgentTimelineLifecycleStateV1::TurnCompleted,
                        detail: None,
                    },
                    created_at_ms: 300,
                },
            }],
        ))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_refused_child_notice_drain_keeps_its_notice_in_the_fallback() {
    let root = TempDir::new().unwrap();
    let (store, prepared, expected) = drained(&root).await;
    let session = &prepared.intent.interaction_session_id;
    let mut shape =
        serde_json::to_value(&store.child_result_notices(session).await.unwrap()[0]).unwrap();
    shape["heardPart"]["inputId"] = json!(fallback());
    shape["updatedAtMs"] = json!(201);
    refuse(&store, &prepared).await;
    assert_eq!(
        serde_json::to_value(&store.child_result_notices(session).await.unwrap()[0]).unwrap(),
        shape
    );
    let page = tail(&store).await;
    assert_eq!(page.queued_inputs.inputs.len(), 1);
    let input = &page.queued_inputs.inputs[0];
    assert_eq!(input.client_message_id, fallback());
    assert_eq!(input.notice.as_ref(), Some(&expected));
    assert_eq!(input.preview, prepared.intent.input);
    assert!(
        !page
            .rows
            .iter()
            .any(|row| matches!(row.item.body, AgentTimelineItemBodyV1::Notice { .. }))
    );
    let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_timeline_rows WHERE json_extract(body_json, '$.type') = 'notice' OR client_message_id = 'child-results-refused-queued'")
        .fetch_one(&store.pool).await.unwrap();
    assert_eq!(
        stored, 2,
        "the failed notice and its queued fallback remain stored"
    );
    let old = read_page(
        &store,
        AgentTimelineReadDirectionV1::Before,
        Some(AgentTimelineCursorV1 {
            sequence: prepared.timeline_cursor.sequence + 1,
            ..prepared.timeline_cursor.clone()
        }),
        1,
    )
    .await;
    assert_eq!(old.rows.len(), 1);
    assert_eq!(old.final_cursor, prepared.timeline_cursor);
    assert!(matches!(
        old.rows[0].item.body,
        AgentTimelineItemBodyV1::ProviderEvidence { .. }
    ));
    old.rows[0].item.body.validate().unwrap();
    let parts = store.child_result_notices(session).await.unwrap();
    assert_eq!(parts[0].heard_part.as_ref().unwrap().input_id, fallback());
    // Completion retries and direct requeue retries change no row or cursor.
    refuse(&store, &prepared).await;
    for at in [205, 210] {
        let mut tx = store.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        crate::agent_queued_steer::requeue_refused_on(
            &mut tx,
            false,
            &interaction_binding(),
            &prepared,
            at,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }
    assert_eq!(store.child_result_notices(session).await.unwrap(), parts);
    assert_eq!(tail(&store).await, page);
    let returned = store
        .unhear_child_result_notices(session, &[fallback()])
        .await
        .unwrap();
    assert_eq!(returned.len(), 1, "interruption finds the fallback ID");
    assert!(returned[0].pending.is_some());
}

#[tokio::test]
async fn a_newer_child_result_taken_first_does_not_change_the_refused_notice() {
    let root = TempDir::new().unwrap();
    let (store, prepared, expected) = drained(&root).await;
    let session = &prepared.intent.interaction_session_id;
    let mut part = store.child_result_notices(session).await.unwrap().remove(0);
    let newer = queued_notice("child-results-newer", "newer result");
    let mut pending = part.heard_part.clone().unwrap();
    pending.input_id = newer.client_message_id.clone();
    pending.marker = "turn_completed:work-5:2".into();
    pending.markdown = "A newer child result.".into();
    part.pending = Some(pending.clone());
    store.put_child_result_notices(&[part]).await.unwrap();
    store.enqueue_agent_turn(&newer, None).await.unwrap();
    refuse(&store, &prepared).await;
    assert_eq!(
        store.child_result_notices(session).await.unwrap()[0]
            .pending
            .as_ref(),
        Some(&pending)
    );
    let later = store
        .prepare_queued_agent_steer(session, &runtime(1), 220)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(later.intent.client_message_id, newer.client_message_id);
    assert!(later.intent.input.contains("A newer child result."));
    let waiting = tail(&store).await.queued_inputs.inputs.remove(0);
    assert_eq!(waiting.notice.as_ref(), Some(&expected));
    assert_eq!(waiting.preview, prepared.intent.input);
    finish(&store).await;
    let taken = store
        .prepare_queued_agent_turn(session, &runtime(1), 301)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(taken.intent.client_message_id, fallback());
    assert_eq!(taken.intent.input, prepared.intent.input);
    assert!(!taken.intent.input.contains("A newer child result."));
    assert!(
        tail(&store)
            .await
            .rows
            .iter()
            .any(
                |row| row.item.client_message_id.as_ref() == Some(&fallback())
                    && matches!(&row.item.body,
            AgentTimelineItemBodyV1::Notice { notice, .. } if notice == &expected)
            )
    );
    // A later heard part is never reassigned by a repeated CAS.
    let parts = store.child_result_notices(session).await.unwrap();
    let mut tx = store.pool.begin().await.unwrap();
    crate::child_result_refused::requeue_on(
        &mut tx,
        session,
        &prepared.intent.client_message_id,
        &fallback(),
        400,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(store.child_result_notices(session).await.unwrap(), parts);
}

#[tokio::test]
async fn refused_child_notice_withdrawal_keeps_revision_checks() {
    let root = TempDir::new().unwrap();
    let (store, prepared, expected) = drained(&root).await;
    refuse(&store, &prepared).await;
    let mut cancel = AgentCancelQueuedTurnV1 {
        schema_version: 1,
        interaction_session_id: prepared.intent.interaction_session_id,
        client_message_id: fallback(),
        notice_revision: Some("wrong-revision".into()),
    };
    assert!(matches!(
        store.cancel_queued_agent_turn(&cancel, 300).await,
        Err(DomainStoreErrorV1::IdentityConflict { .. })
    ));
    cancel.notice_revision = Some(expected.revision);
    let receipt = store.cancel_queued_agent_turn(&cancel, 301).await.unwrap();
    assert_eq!(receipt.state, AgentQueuedTurnStateV1::Canceled);
    assert_eq!(receipt.intent.input, prepared.intent.input);
}

#[tokio::test]
async fn pruned_child_history_keeps_the_fallback_words_and_allows_take_or_withdraw() {
    for withdraw in [false, true] {
        let root = TempDir::new().unwrap();
        let (store, prepared, expected) = drained(&root).await;
        refuse(&store, &prepared).await;
        let session = &prepared.intent.interaction_session_id;
        sqlx::query("DELETE FROM agent_timeline_rows WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 AND sequence = ?3")
            .bind(session.as_str()).bind(prepared.timeline_cursor.epoch.as_str()).bind(prepared.timeline_cursor.sequence)
            .execute(&store.pool).await.unwrap();
        let waiting = tail(&store).await.queued_inputs.inputs.remove(0);
        assert_eq!(waiting.preview, prepared.intent.input);
        assert!(waiting.notice.is_none());
        if withdraw {
            let canceled = store
                .cancel_queued_agent_turn(
                    &AgentCancelQueuedTurnV1 {
                        schema_version: 1,
                        interaction_session_id: session.clone(),
                        client_message_id: fallback(),
                        notice_revision: Some(expected.revision),
                    },
                    300,
                )
                .await
                .unwrap();
            assert_eq!(canceled.intent.input, prepared.intent.input);
        } else {
            finish(&store).await;
            let taken = store
                .prepare_queued_agent_turn(session, &runtime(1), 301)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(taken.intent.input, prepared.intent.input);
            assert_eq!(taken.intent.client_message_id, fallback());
        }
        assert!(tail(&store).await.queued_inputs.inputs.is_empty());
    }
}

#[tokio::test]
async fn refused_child_notice_reads_use_existing_keys() {
    let root = TempDir::new().unwrap();
    let (store, prepared, _) = drained(&root).await;
    let plan = sqlx::query(sqlx::AssertSqlSafe(format!(
        "EXPLAIN QUERY PLAN {}",
        crate::child_result_refused::READ
    )))
    .bind(prepared.intent.interaction_session_id.as_str())
    .bind(prepared.intent.client_message_id.as_str())
    .fetch_all(&store.pool)
    .await
    .unwrap();
    let details: Vec<String> = plan.iter().map(|row| row.get("detail")).collect();
    println!("{}", details.join("\n"));
    for alias in ["first", "session", "history"] {
        assert!(
            details
                .iter()
                .any(|line| line.contains(&format!("SEARCH {alias} USING INDEX"))),
            "{details:?}"
        );
        assert!(
            !details
                .iter()
                .any(|line| line.contains(&format!("SCAN {alias}"))),
            "{details:?}"
        );
    }
}

#[tokio::test]
async fn a_failed_child_notice_without_a_fallback_stays_visible() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("child-without-fallback.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let intent = AgentStartTurnIntentV1 {
        client_message_id: AgentClientMessageIdV1::new("child-steer").unwrap(),
        ..start_turn()
    };
    store
        .put_child_result_notices(&[notice("work-5", Some("child-steer"))])
        .await
        .unwrap();
    let prepared = store
        .record_agent_steer_intent(&intent, None)
        .await
        .unwrap();
    refuse(&store, &prepared).await;
    let page = tail(&store).await;
    assert!(page.queued_inputs.inputs.is_empty());
    assert!(
        page.rows
            .iter()
            .any(
                |row| row.item.client_message_id.as_ref() == Some(&intent.client_message_id)
                    && matches!(row.item.body, AgentTimelineItemBodyV1::Notice { .. })
            )
    );
}

#[tokio::test]
async fn child_move_waits_for_the_queued_steer_receipt() {
    let root = TempDir::new().unwrap();
    let (store, prepared, _) = drained(&root).await;
    let run = OperationIdV1::new("work-5").unwrap();
    let mut tx = store.pool.begin().await.unwrap();
    let result = crate::child_result_notices::detach_on(&mut tx, &run, None, 201, false).await;
    assert!(
        result.is_err(),
        "a pending provider receipt must fence the move"
    );
    tx.rollback().await.unwrap();
    refuse(&store, &prepared).await;
    let mut tx = store.pool.begin().await.unwrap();
    crate::child_result_notices::detach_on(&mut tx, &run, None, 205, false)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(tail(&store).await.queued_inputs.inputs.is_empty());
    let part = store.child_result_notice(&run).await.unwrap().unwrap();
    assert!(part.heard.is_none() && part.heard_turn.is_none());
}

#[tokio::test]
async fn child_move_fences_old_writes_even_if_the_part_did_not_change() {
    let root = TempDir::new().unwrap();
    let (store, prepared, _) = drained(&root).await;
    let session = &prepared.intent.interaction_session_id;
    refuse(&store, &prepared).await;
    sqlx::query("INSERT INTO agent_notice_parents (agent_id,parent_id) VALUES ('agent-work-5','other'),('agent-work-6','other')").execute(&store.pool).await.unwrap();
    let returned = store
        .unhear_child_result_notices(session, &[fallback()])
        .await
        .unwrap();
    assert!(returned.is_empty());
    let stale = notice("work-6", Some("child-results-2"));
    assert!(
        store
            .replace_child_result_notices(&[(None, stale)])
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_late_refusal_does_not_queue_a_detached_notice() {
    let root = TempDir::new().unwrap();
    let (store, prepared, _) = drained(&root).await;
    // The removed conversation no longer holds this worker's part.
    let run = OperationIdV1::new("work-5").unwrap();
    let mut tx = store.pool.begin().await.unwrap();
    crate::child_result_notices::detach_on(&mut tx, &run, None, 200, true)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    sqlx::query(
        "INSERT INTO agent_notice_parents(agent_id,parent_id) VALUES('agent-work-5','next')",
    )
    .execute(&store.pool)
    .await
    .unwrap();
    refuse(&store, &prepared).await;
    assert!(tail(&store).await.queued_inputs.inputs.is_empty());
}

#[tokio::test]
async fn moving_one_refused_part_keeps_the_sibling_in_the_queue() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("child-refused.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let input = queued_notice("child-results-refused", "Both finished.");
    store.enqueue_agent_turn(&input, None).await.unwrap();
    let parts = ["work-5", "work-6"].map(|run| notice(run, Some(input.client_message_id.as_str())));
    store.put_child_result_notices(&parts).await.unwrap();
    let prepared = store
        .prepare_queued_agent_steer(&input.interaction_session_id, &input.runtime, 200)
        .await
        .unwrap()
        .unwrap();
    refuse(&store, &prepared).await;
    let mut tx = store.pool.begin().await.unwrap();
    crate::child_result_notices::detach_on(&mut tx, &parts[0].operation_id, None, 205, false)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let queued = tail(&store).await.queued_inputs.inputs;
    assert_eq!(queued.len(), 1);
    assert!(queued[0].preview.contains("work-6"));
    assert!(!queued[0].preview.contains("work-5"));
}

#[tokio::test]
async fn refusal_keeps_the_earlier_words_after_a_newer_result_was_heard() {
    refusal_after_newer(&["work-5"]).await;
}

#[tokio::test]
async fn refusal_keeps_both_workers_after_a_newer_result_was_heard() {
    refusal_after_newer(&["work-5", "work-6"]).await;
}

async fn refusal_after_newer(runs: &[&str]) {
    let root = TempDir::new().unwrap();
    let (store, prepared, expected) = drained_for(&root, runs).await;
    for run in runs {
        spawn_worker(&store, run, false).await;
    }
    let mut newer = notice("work-5", Some("newer"));
    let pending = newer.pending.as_mut().unwrap();
    pending.marker = "turn_completed:work-5:2".into();
    pending.markdown = "Second turn.".into();
    newer.hear_pending();
    store
        .put_child_result_notices(std::slice::from_ref(&newer))
        .await
        .unwrap();
    refuse(&store, &prepared).await;
    let waiting = tail(&store).await.queued_inputs.inputs;
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].notice.as_ref(), Some(&expected));
    assert_eq!(waiting[0].preview, prepared.intent.input);
    assert_eq!(
        store
            .child_result_notice(&newer.operation_id)
            .await
            .unwrap()
            .as_ref(),
        Some(&newer)
    );
}

#[tokio::test]
async fn an_ordinary_terminal_delivery_is_not_a_transfer() {
    let root = TempDir::new().unwrap();
    let (store, prepared, expected) = drained(&root).await;
    spawn_worker(&store, "work-5", false).await;
    let mut part = notice("work-5", None);
    let outcome = ChildOutcomeV1::TurnCompleted;
    let marker = "turn_completed:work-5:2".to_string();
    part.hear_without_notice(marker.clone(), outcome);
    let delivered = crate::TerminalPart {
        run: part.operation_id.clone(),
        outcome_id: "later".into(),
        marker,
        name: "work-5".into(),
        outcome: Some(outcome),
        title: "Finished".into(),
        markdown: "Second turn.".into(),
    };
    store
        .link_child_message(&[delivered], "later")
        .await
        .unwrap();
    store.put_child_result_notices(&[part]).await.unwrap();
    refuse(&store, &prepared).await;
    let waiting = tail(&store).await.queued_inputs.inputs;
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].notice.as_ref(), Some(&expected));
}
