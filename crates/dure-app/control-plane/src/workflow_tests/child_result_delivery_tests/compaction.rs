//! Recovery through the real conversation journal.
use super::*;
use crate::agent_compaction::{read, report_current_for_test};

#[tokio::test]
async fn an_unanswered_background_steer_is_settled_even_after_restart() {
    let (_root, mut state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![]).await;
    let mut busy = BusyCoordinator::start(&state).await;
    let body = compaction_load(&state, &busy, 0).await;
    let binding = busy.coordinator.binding.clone();
    let id = &binding.agent_id;
    read(&state, &body).await.unwrap();
    busy.provider
        .refuse_steers(crate::agent_conversation::STEER_UNANSWERED);
    report_current_for_test(&state, id).await;
    *busy.provider.steer_refusal.lock().unwrap() = None;
    busy.end_turn(&state).await;
    let intent =
        crate::agent_inbox::input_intent(&binding, "next-turn".into(), "again".into()).unwrap();
    state
        .agent_conversations
        .start_turn_intent(&intent, None)
        .await
        .unwrap();
    for _ in 0..2 {
        read(&state, &body).await.unwrap();
        report_current_for_test(&state, id).await;
        assert_eq!(busy.provider.steered().len(), 46);
        assert_eq!(
            read(&state, &body).await.unwrap()["compaction"]["toldAgent"],
            false
        );
        state.compactions = Default::default();
    }
}

async fn restart_with_suffix(suffix: &str) -> Value {
    let (_root, mut state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![]).await;
    let busy = BusyCoordinator::start(&state).await;
    let body = compaction_load(&state, &busy, 0).await;
    let binding = &busy.coordinator.binding;
    read(&state, &body).await.unwrap();
    report_current_for_test(&state, &binding.agent_id).await;
    let key = busy
        .provider
        .steer_ids
        .lock()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    let intent =
        crate::agent_inbox::input_intent(binding, format!("{key}{suffix}"), "advice".into())
            .unwrap();
    state
        .agent_conversations
        .deliver_input(&intent, None)
        .await
        .unwrap();
    state.compactions = Default::default();
    read(&state, &body).await.unwrap()["compaction"].take()
}

#[tokio::test]
async fn a_requeued_attempt_recovers_the_original_episode() {
    for suffix in ["-queued", "-2-queued"] {
        let fact = restart_with_suffix(suffix).await;
        assert_eq!(fact["line"], "messages");
        assert_eq!(fact["toldAgent"], true);
    }
}

#[tokio::test]
async fn an_unreadable_attempt_cannot_disable_subsequent_updates() {
    assert_eq!(
        restart_with_suffix("-not-an-attempt").await["messageCount"],
        46
    );
}

#[tokio::test]
async fn an_ancient_receipt_does_not_pull_old_deliveries_into_a_cold_read() {
    let (_root, mut state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![]).await;
    let busy = BusyCoordinator::start(&state).await;
    let id = &busy.coordinator.binding.agent_id;
    let body = compaction_load(&state, &busy, 0).await;
    read(&state, &body).await.unwrap();
    report_current_for_test(&state, id).await;
    let db = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE agent_turn_effects SET updated_at_ms=updated_at_ms-30*3600000")
        .execute(&db)
        .await
        .unwrap();
    // Backfill more than two pages so filtering after a full scan fails.
    sqlx::query("UPDATE agent_timeline_rows SET created_at_ms=max(0,created_at_ms-30*3600000)")
        .execute(&db)
        .await
        .unwrap();
    compaction_load(&state, &busy, 1).await;
    sqlx::query("UPDATE agent_timeline_rows SET sequence=sequence+600")
        .execute(&db)
        .await
        .unwrap();
    // Make the backfill point to an old pending input. The cursor stops
    // immediately before the oldest pending row the reader actually saw.
    sqlx::query(
        "UPDATE agent_turn_effects SET state='prepared' WHERE client_message_id='dure-send-0-0'",
    )
    .execute(&db)
    .await
    .unwrap();
    sqlx::query("WITH RECURSIVE history(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM history WHERE n<600)
        INSERT INTO agent_timeline_rows(interaction_session_id,timeline_epoch,sequence,item_id,client_message_id,body_json,created_at_ms)
        SELECT ?,?,n,'user-message-old-'||n,'dure-send-0-0','{}',? FROM history")
        .bind(busy.coordinator.binding.interaction_session_id.as_str())
        .bind(busy.coordinator.binding.timeline_epoch.as_str())
        .bind(crate::now_ms().unwrap()-30*3_600_000)
        .execute(&db).await.unwrap();
    state.compactions = Default::default();
    let fact = read(&state, &body).await.unwrap();
    assert_eq!(fact["compaction"]["messageCount"], 46);
    // One current page and one entirely old page, then stop.
    let cursor = crate::agent_compaction::checks::input_cursor(&state, id).await;
    let rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM agent_timeline_rows WHERE interaction_session_id=? AND timeline_epoch=? AND sequence>?",
    )
        .bind(busy.coordinator.binding.interaction_session_id.as_str())
        .bind(busy.coordinator.binding.timeline_epoch.as_str())
        .bind(cursor).fetch_one(&db).await.unwrap();
    assert_eq!(rows, 512);
    assert_eq!(fact["compaction"]["toldAgent"], false);
}

#[tokio::test]
async fn a_resting_manager_cannot_delay_the_sixth_compaction_notice_to_the_agent() {
    let (_root, state, _, prompts) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![DeliveryOutcome::Succeed]).await;
    let manager = manage_coordinator(&state).await;
    let (child, _repository) =
        spawn_child_linked_to(&state, json!({"parentAgent": {"agentId": manager}})).await;
    let id = &child.plan.agent_id;
    let resting = state
        .store
        .agent_checkpoint_binding_authority(&manager)
        .await
        .unwrap()
        .unwrap();
    let working = state
        .store
        .agent_checkpoint_binding_authority(id)
        .await
        .unwrap()
        .unwrap();
    report_child(&state, &resting, "ready", "waiting", ("none", None), "1");
    super::super::terminal_inbox_tests::report(&state, &working, "working", ("none", None));
    let now = crate::now_ms().unwrap();
    let ends = [now - 5, now - 4, now - 3, now - 2, now - 1, now];
    crate::agent_compaction::manager_stops_for_test(&state, id, &ends[..5], now).await;
    assert!(prompts.requests().is_empty());
    assert_eq!(
        crate::agent_compaction::checks::waiting_for(&state, id),
        Some(manager)
    );
    for _ in 0..2 {
        crate::agent_compaction::manager_stops_for_test(&state, id, &ends, now).await;
    }
    let sent = prompts.requests();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].session.session_id, working.binding.session_id);
    assert!(sent[0].handoff.contains("you compacted 6 times"));
    assert_eq!(
        crate::agent_compaction::checks::waiting_for(&state, id),
        None
    );
}
