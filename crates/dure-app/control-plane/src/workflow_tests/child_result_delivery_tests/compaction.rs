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
    sqlx::query("WITH RECURSIVE history(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM history WHERE n<600)
        INSERT INTO agent_timeline_rows(interaction_session_id,timeline_epoch,sequence,item_id,body_json,created_at_ms)
        SELECT ?,?,n,'old-'||n,'{}',? FROM history")
        .bind(busy.coordinator.binding.interaction_session_id.as_str())
        .bind(busy.coordinator.binding.timeline_epoch.as_str())
        .bind(crate::now_ms().unwrap()-30*3_600_000)
        .execute(&db).await.unwrap();
    state.compactions = Default::default();
    let fact = read(&state, &body).await.unwrap();
    assert_eq!(fact["compaction"]["messageCount"], 46);
    // One current page and one entirely old page, then stop.
    assert_eq!(
        crate::agent_compaction::checks::rows_read(&state, id).await,
        512
    );
    assert_eq!(fact["compaction"]["toldAgent"], false);
}
