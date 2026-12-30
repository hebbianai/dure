use super::*;
use crate::{KEPT_SOURCE_RECEIPTS, WriteReceiptTrim, WriteReceiptTrimStep};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

async fn trim_at(store: &SqliteDomainStore, now_ms: i64) {
    let mut trim = WriteReceiptTrim::default();
    while store.trim_write_receipts(&mut trim, now_ms).await.unwrap() == WriteReceiptTrimStep::More
    {
    }
}

/// The provider sequences with a receipt, by runtime.
async fn receipts(store: &SqliteDomainStore, runtime: AgentProviderRuntimeFenceV1) -> Vec<i64> {
    sqlx::query_scalar(
        "SELECT provider_sequence FROM agent_timeline_source_receipts \
         WHERE runtime_generation = ?1 ORDER BY provider_sequence",
    )
    .bind(runtime.runtime_generation)
    .fetch_all(&store.pool)
    .await
    .unwrap()
}

async fn commit(
    store: &SqliteDomainStore,
    generation: u32,
    sequences: std::ops::RangeInclusive<i64>,
) {
    for sequence in sequences {
        let mut event = provider_event(sequence, Vec::new());
        event.event.runtime = runtime(generation);
        store.apply_agent_provider_event(&event).await.unwrap();
    }
}

async fn replace_runtime(store: &SqliteDomainStore) {
    store
        .replace_agent_interaction_runtime(&AgentRuntimeReplacementV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: interaction_binding().interaction_session_id,
            expected_binding_revision: 1,
            source: runtime(1),
            source_execution_profile: interaction_binding().execution_profile,
            target: runtime(2),
            target_execution_profile: interaction_binding().execution_profile,
            provider_conversation_ref: Some("conversation-1".into()),
            replaced_at_ms: 1_000,
            target_provider_id: None,
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn a_trim_keeps_the_current_runtimes_newest_receipts_and_none_of_a_retired_one() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("trim.sqlite")).await;
    commit(&store, 1, 1..=3).await;
    replace_runtime(&store).await;
    let last = KEPT_SOURCE_RECEIPTS + 120;
    commit(&store, 2, 1..=last).await;

    trim_at(&store, 0).await;

    let kept = (121..=last).collect::<Vec<_>>();
    assert_eq!(receipts(&store, runtime(1)).await, Vec::<i64>::new());
    assert_eq!(receipts(&store, runtime(2)).await, kept);
    trim_at(&store, 0).await;
    assert_eq!(
        receipts(&store, runtime(2)).await,
        kept,
        "a repeat finds nothing"
    );
}

#[tokio::test]
async fn an_event_older_than_its_receipt_is_a_duplicate_and_the_stream_goes_on() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("replay.sqlite")).await;
    let said = |sequence| {
        provider_event(
            sequence,
            vec![session_lifecycle(
                "ready",
                AgentTimelineLifecycleStateV1::SessionReady,
                120,
            )],
        )
    };
    store.apply_agent_provider_event(&said(1)).await.unwrap();
    let last = KEPT_SOURCE_RECEIPTS + 2;
    commit(&store, 1, 2..=last).await;
    trim_at(&store, 0).await;
    assert_eq!(receipts(&store, runtime(1)).await[0], 3);
    let before = tail(&store).await;

    let replayed = store.apply_agent_provider_event(&said(1)).await.unwrap();
    assert!(replayed.duplicate && !replayed.timeline_changed);
    assert_eq!(replayed.provider_cursor.committed_through_sequence, last);
    assert_eq!(tail(&store).await, before);
    let mut changed = provider_event(3, Vec::new());
    changed.source_fingerprint = "another event".into();
    assert!(
        store.apply_agent_provider_event(&changed).await.is_err(),
        "one with its receipt is still compared with it"
    );

    commit(&store, 1, last + 1..=last + 1).await;
}

#[tokio::test]
async fn an_unsettled_transition_or_close_keeps_both_runtimes_receipts() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("unsettled.sqlite")).await;
    commit(&store, 1, 1..=3).await;
    replace_runtime(&store).await;
    let last = KEPT_SOURCE_RECEIPTS + 1;
    commit(&store, 2, 1..=last).await;
    let everything = (1..=last).collect::<Vec<_>>();
    sqlx::query(
        "INSERT INTO agent_runtime_transitions (operation_id, idempotency_key, agent_id, state, \
         journal_revision, record_json, created_at_ms, updated_at_ms) \
         VALUES ('move', 'move', 'agent-1', 'admitted', 1, '{}', 1, 1)",
    )
    .execute(&store.pool)
    .await
    .unwrap();
    for state in [
        "admitted",
        "source_stopped",
        "repair_required",
        "target_started",
    ] {
        sqlx::query("UPDATE agent_runtime_transitions SET state = ?1, journal_revision = 1")
            .bind(state)
            .execute(&store.pool)
            .await
            .unwrap();
        trim_at(&store, 0).await;
        assert_eq!(receipts(&store, runtime(1)).await, [1, 2, 3], "{state}");
        assert_eq!(receipts(&store, runtime(2)).await, everything, "{state}");
    }

    for statement in [
        "UPDATE agent_runtime_transitions SET state = 'committed'",
        "INSERT INTO agent_runtime_closes (operation_id, idempotency_key, agent_id, state, \
         journal_revision, record_json, created_at_ms, updated_at_ms) \
         VALUES ('close', 'close', 'agent-1', 'admitted', 1, '{}', 1, 1)",
    ] {
        sqlx::query(statement).execute(&store.pool).await.unwrap();
    }
    trim_at(&store, 0).await;
    assert_eq!(
        receipts(&store, runtime(1)).await,
        [1, 2, 3],
        "a close waits"
    );

    sqlx::query("UPDATE agent_runtime_closes SET state = 'stopped', journal_revision = 2")
        .execute(&store.pool)
        .await
        .unwrap();
    trim_at(&store, 0).await;
    assert_eq!(receipts(&store, runtime(1)).await, Vec::<i64>::new());
    assert_eq!(receipts(&store, runtime(2)).await, everything[1..]);
}

#[tokio::test]
async fn a_store_under_upgrade_is_left_alone() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("upgrade.sqlite")).await;
    commit(&store, 1, 1..=3).await;
    replace_runtime(&store).await;
    sqlx::query("UPDATE store_metadata SET schema_version = schema_version + 1")
        .execute(&store.pool)
        .await
        .unwrap();

    trim_at(&store, 0).await;

    assert_eq!(receipts(&store, runtime(1)).await, [1, 2, 3]);
}

#[tokio::test]
async fn a_view_write_can_be_repeated_for_seven_days() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("views.sqlite")).await;
    for (key, written_at_ms) in [("older", 1), ("week-old", DAY_MS)] {
        sqlx::query(
            "INSERT INTO client_view_write_receipts (idempotency_key, schema_version, tenant_id, \
             user_id, client_id, client_generation, client_instance_id, view_id, \
             expected_revision, presentation_json, result_revision, result_updated_at_ms) \
             VALUES (?1, 1, 't', 'u', 'c', 1, 'i', 'v', 0, '{}', 1, ?2)",
        )
        .bind(key)
        .bind(written_at_ms)
        .execute(&store.pool)
        .await
        .unwrap();
    }

    trim_at(&store, 8 * DAY_MS).await;

    let kept: Vec<String> =
        sqlx::query_scalar("SELECT idempotency_key FROM client_view_write_receipts")
            .fetch_all(&store.pool)
            .await
            .unwrap();
    assert_eq!(kept, ["week-old"]);
}

#[tokio::test]
async fn a_batch_that_fails_leaves_its_receipts_to_the_next_try() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("failed.sqlite")).await;
    commit(&store, 1, 1..=3).await;
    replace_runtime(&store).await;
    // The receipts are removed, then the commit fails on a deferred reference.
    for statement in [
        "CREATE TABLE fault (agent_id TEXT REFERENCES agents(agent_id) \
         DEFERRABLE INITIALLY DEFERRED)",
        "CREATE TRIGGER fail_trim AFTER DELETE ON agent_timeline_source_receipts \
         BEGIN INSERT INTO fault VALUES ('nobody'); END",
    ] {
        sqlx::query(statement).execute(&store.pool).await.unwrap();
    }
    let mut trim = WriteReceiptTrim::default();
    let mut step = store.trim_write_receipts(&mut trim, 0).await;
    while step == Ok(WriteReceiptTrimStep::More) {
        step = store.trim_write_receipts(&mut trim, 0).await;
    }
    assert!(step.is_err(), "{step:?}");
    assert_eq!(receipts(&store, runtime(1)).await, [1, 2, 3]);
    sqlx::query("DROP TRIGGER fail_trim")
        .execute(&store.pool)
        .await
        .unwrap();

    // The same trim goes on, from the start.
    while store.trim_write_receipts(&mut trim, 0).await.unwrap() == WriteReceiptTrimStep::More {}

    assert_eq!(receipts(&store, runtime(1)).await, Vec::<i64>::new());
}

#[tokio::test]
async fn the_source_receipt_statements_read_every_table_by_an_index() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("plan.sqlite")).await;
    for statement in [
        crate::write_receipts::next_streams(),
        crate::write_receipts::delete_source_receipts_statement(),
    ] {
        let plan: Vec<(i64, i64, i64, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "EXPLAIN QUERY PLAN {statement}"
        )))
        .bind("")
        .bind("")
        .bind("")
        .bind(1)
        .bind(1)
        .fetch_all(&store.pool)
        .await
        .unwrap();
        let steps: Vec<_> = plan.into_iter().map(|step| step.3).collect();
        assert!(
            !steps.iter().any(|step| step.contains("SCAN")),
            "{steps:#?}"
        );
    }
}

/// A reader keeps the write-ahead log from being copied back, so the trim
/// waits for it instead of making the log longer.
#[tokio::test]
async fn a_batch_waits_until_the_write_ahead_log_is_copied_back() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("log.sqlite");
    let store = provision(&path).await;
    commit(&store, 1, 1..=3).await;
    let mut reader = SqliteConnection::connect_with(&writable_connect_options(&path))
        .await
        .unwrap();
    for statement in ["BEGIN", "SELECT COUNT(*) FROM agents"] {
        sqlx::query(statement).fetch_all(&mut reader).await.unwrap();
    }
    replace_runtime(&store).await;

    let mut trim = WriteReceiptTrim::default();
    for _ in 0..20 {
        let step = store.trim_write_receipts(&mut trim, 0).await.unwrap();
        assert_eq!(step, WriteReceiptTrimStep::More);
    }
    assert_eq!(receipts(&store, runtime(1)).await, [1, 2, 3]);

    sqlx::query("COMMIT").execute(&mut reader).await.unwrap();
    while store.trim_write_receipts(&mut trim, 0).await.unwrap() == WriteReceiptTrimStep::More {}
    assert_eq!(receipts(&store, runtime(1)).await, Vec::<i64>::new());
}

#[tokio::test]
async fn an_effectively_stopped_agent_trims_all_current_runtime_receipts() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("stopped.sqlite")).await;
    commit(&store, 1, 1..=10).await;
    // Record a runtime selection and an effective stopped close matching its revision.
    sqlx::query(
        "INSERT INTO agent_runtime_selections (agent_id, schema_version, provider_id, \
         interaction_profile, revision, selection_json, updated_at_ms) \
         VALUES ('agent-1', 1, 'codex', 'structured_protocol', 1, '{}', 100)",
    )
    .execute(&store.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO agent_runtime_closes (operation_id, idempotency_key, agent_id, state, \
         journal_revision, record_json, created_at_ms, updated_at_ms) \
         VALUES ('close-1', 'close-key-1', 'agent-1', 'stopped', 2, \
                 '{\"intent\":{\"source\":{\"revision\":1}}}', 100, 120)",
    )
    .execute(&store.pool)
    .await
    .unwrap();

    trim_at(&store, 0).await;

    assert_eq!(
        receipts(&store, runtime(1)).await,
        Vec::<i64>::new(),
        "a settled stopped agent must not keep source receipts indefinitely"
    );
}

#[tokio::test]
async fn a_trim_clears_duplicate_and_aged_source_retained_transitions_without_touching_others() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("retained-trim.sqlite")).await;
    let now = 20 * DAY_MS;
    let hour = 60 * 60 * 1000;

    let insert = |op: &str, state: &str, updated_at_ms: i64| {
        let pool = store.pool.clone();
        let op = op.to_owned();
        let state = state.to_owned();
        async move {
            sqlx::query(
                "INSERT INTO agent_runtime_transitions (operation_id, idempotency_key, agent_id, \
                 state, journal_revision, record_json, created_at_ms, updated_at_ms) \
                 VALUES (?1, ?1, 'agent-1', ?2, 2, '{}', ?3, ?3)",
            )
            .bind(op)
            .bind(state)
            .bind(updated_at_ms)
            .execute(&pool)
            .await
            .unwrap();
        }
    };

    // Older duplicates past 1 hour: removed.
    insert("retained-old-1", "source_retained", now - 3 * DAY_MS).await;
    insert("retained-old-2", "source_retained", now - 2 * hour).await;
    // Older duplicate referenced by a transition request receipt: preserved.
    insert("retained-requested", "source_retained", now - 10 * DAY_MS).await;
    sqlx::query(
        "INSERT INTO agent_runtime_transition_requests \
         (idempotency_key, agent_id, fingerprint, outcome_json) \
         VALUES ('req-1', 'agent-1', 'fp-1', \
                 '{\"kind\":\"transition\",\"operationId\":\"retained-requested\"}')",
    )
    .execute(&store.pool)
    .await
    .unwrap();
    // Recent duplicate within 1 hour: kept briefly for replay.
    insert(
        "retained-recent-dup",
        "source_retained",
        now - 30 * 60 * 1000,
    )
    .await;
    // Newest retained row for agent-1 (newer than recent-dup, within 7 days): kept.
    insert("retained-newest", "source_retained", now - 10 * 60 * 1000).await;
    // Non-retained states must never be deleted by upkeep.
    insert("committed-old", "committed", now - 15 * DAY_MS).await;
    insert("stopped-old", "source_stopped", now - 15 * DAY_MS).await;

    // While agent-1 has an unfinished recovery attempt, upkeep keeps all of
    // its source_retained rows intact (recovery derives operation IDs via hash).
    sqlx::query(
        "INSERT INTO agent_recoveries (attempt_id, agent_id, record_json) \
         VALUES ('rec-1', 'agent-1', '{\"stopped\":null}')",
    )
    .execute(&store.pool)
    .await
    .unwrap();
    trim_at(&store, now).await;

    async fn remaining(pool: &sqlx::SqlitePool) -> Vec<String> {
        sqlx::query_scalar::<_, String>(
            "SELECT operation_id FROM agent_runtime_transitions ORDER BY rowid",
        )
        .fetch_all(pool)
        .await
        .unwrap()
    }
    assert_eq!(
        remaining(&store.pool).await,
        vec![
            "retained-old-1",
            "retained-old-2",
            "retained-requested",
            "retained-recent-dup",
            "retained-newest",
            "committed-old",
            "stopped-old",
        ]
    );

    // Once the recovery finishes, older duplicates past 1 hour are removed
    // while referenced, recent-duplicate, newest, and non-retained rows stay.
    sqlx::query("DELETE FROM agent_recoveries WHERE attempt_id = 'rec-1'")
        .execute(&store.pool)
        .await
        .unwrap();
    trim_at(&store, now).await;
    assert_eq!(
        remaining(&store.pool).await,
        vec![
            "retained-requested",
            "retained-recent-dup",
            "retained-newest",
            "committed-old",
            "stopped-old",
        ]
    );

    // After 8 more days, unreferenced source_retained rows age out while
    // referenced, committed, and source_stopped rows remain untouched.
    trim_at(&store, now + 8 * DAY_MS).await;
    assert_eq!(
        remaining(&store.pool).await,
        vec!["retained-requested", "committed-old", "stopped-old"]
    );
}
