//! A runtime that reconciles its provider's history through its own events
//! settles it once it has attached: the store decides from its rows whether
//! the timeline holds the whole history the provider resumes from.

use super::*;
use dure_app::{
    AgentContinueTurnRequestV1, AgentTimelineMessageRoleV1, AgentTimelinePageV1,
    PROVIDER_HISTORY_TRUNCATED_BOUNDARY_V1, PROVIDER_TRANSCRIPT_WINDOW_HISTORY_BOUNDARY_V1,
};

fn row(id: &str, body: AgentTimelineItemBodyV1) -> AgentTimelineMutationV1 {
    AgentTimelineMutationV1::Append {
        item: AgentTimelineItemDraftV1 {
            item_id: AgentTimelineItemIdV1::new(id).unwrap(),
            turn_id: None,
            client_message_id: None,
            provider_message_id: None,
            body,
            created_at_ms: 0,
        },
    }
}

fn message(id: &str, role: AgentTimelineMessageRoleV1) -> AgentTimelineMutationV1 {
    row(
        id,
        AgentTimelineItemBodyV1::Message {
            role,
            markdown: format!("text of {id}"),
        },
    )
}

pub(super) fn boundary(reason: &str) -> AgentTimelineMutationV1 {
    row(
        &format!("boundary-{reason}"),
        AgentTimelineItemBodyV1::HistoryBoundary {
            reason: reason.into(),
            requested_after_provider_sequence: 0,
            dropped_through_provider_sequence: 1,
        },
    )
}

pub(super) fn settle() -> AgentTimelineMutationV1 {
    AgentTimelineMutationV1::SettleHistory { settled_at_ms: 150 }
}

/// A Terminal Agent moved into Chat: the binding names the provider
/// conversation, whose history the runtime has yet to reconcile.
async fn moved_into_chat(root: &TempDir) -> SqliteDomainStore {
    provision_with_binding(
        &root.path().join("settle.sqlite"),
        AgentInteractionBindingV1 {
            history_complete: false,
            ..interaction_binding()
        },
    )
    .await
}

async fn commit(store: &SqliteDomainStore, sequence: i64, mutations: Vec<AgentTimelineMutationV1>) {
    store
        .apply_agent_provider_event(&provider_event(sequence, mutations))
        .await
        .unwrap();
}

async fn continuation(store: &SqliteDomainStore) -> Option<dure_app::AgentTurnEffectReceiptV1> {
    let page: AgentTimelinePageV1 = tail(store).await;
    store
        .prepare_agent_continuation_turn(&AgentContinueTurnRequestV1 {
            intent: start_turn(),
            expected_cursor: page.final_cursor,
        })
        .await
        .unwrap()
}

/// Before the settle, nothing ever completed a history reconciled through
/// provider events, so an Agent moved into Chat never took automatic input:
/// its goal never continued and provider recovery never started.
#[tokio::test]
async fn a_history_reconciled_through_provider_events_settles_complete() {
    let root = TempDir::new().unwrap();
    let store = moved_into_chat(&root).await;
    commit(
        &store,
        1,
        vec![
            message("terminal-user", AgentTimelineMessageRoleV1::User),
            message("terminal-answer", AgentTimelineMessageRoleV1::Assistant),
        ],
    )
    .await;
    assert!(!tail(&store).await.binding.history_complete);
    assert!(continuation(&store).await.is_none());

    let receipt = store
        .apply_agent_provider_event(&provider_event(2, vec![settle()]))
        .await
        .unwrap();
    assert!(receipt.timeline_changed, "views read the settled binding");
    let page = tail(&store).await;
    assert!(page.binding.history_complete);
    assert_eq!(page.rows.len(), 2, "settling appends no row");
    assert!(continuation(&store).await.is_some());

    let replay = store
        .apply_agent_provider_event(&provider_event(2, vec![settle()]))
        .await
        .unwrap();
    assert!(replay.duplicate);
    assert!(!replay.timeline_changed);
}

/// A Chat-created Agent's history is complete. After a Terminal round trip
/// longer than the attach reads, the window's boundary leaves history out.
#[tokio::test]
async fn a_window_left_out_settles_a_complete_history_incomplete() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("settle.sqlite")).await;
    commit(
        &store,
        1,
        vec![message("chat-user", AgentTimelineMessageRoleV1::User)],
    )
    .await;
    commit(
        &store,
        2,
        vec![
            boundary(PROVIDER_HISTORY_TRUNCATED_BOUNDARY_V1),
            message("terminal-answer", AgentTimelineMessageRoleV1::Assistant),
        ],
    )
    .await;
    assert!(!tail(&store).await.binding.history_complete);

    let receipt = store
        .apply_agent_provider_event(&provider_event(3, vec![settle()]))
        .await
        .unwrap();
    assert!(!receipt.timeline_changed);
    assert!(!tail(&store).await.binding.history_complete);
    assert!(continuation(&store).await.is_none());

    // A later attach that meets the held rows settles the same way.
    let again = store
        .apply_agent_provider_event(&provider_event(4, vec![settle()]))
        .await
        .unwrap();
    assert!(!again.timeline_changed);
    assert!(!tail(&store).await.binding.history_complete);
}

/// Every boundary but a compaction's leaves out history the provider resumes
/// from, whether or not a reader can page it in.
#[tokio::test]
async fn only_a_compaction_boundary_settles_complete() {
    for (reason, complete) in [
        (PROVIDER_COMPACTION_HISTORY_BOUNDARY_V1, true),
        (PROVIDER_TRANSCRIPT_WINDOW_HISTORY_BOUNDARY_V1, false),
        (PROVIDER_HISTORY_TRUNCATED_BOUNDARY_V1, false),
    ] {
        let root = TempDir::new().unwrap();
        let store = moved_into_chat(&root).await;
        commit(
            &store,
            1,
            vec![
                boundary(reason),
                message("window-user", AgentTimelineMessageRoleV1::User),
            ],
        )
        .await;
        commit(&store, 2, vec![settle()]).await;
        assert_eq!(
            tail(&store).await.binding.history_complete,
            complete,
            "{reason}"
        );
    }
}

/// Provider events the host dropped stay missing: settling does not undo the
/// replay gap's boundary.
#[tokio::test]
async fn a_replay_gap_keeps_a_settled_history_incomplete() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("settle.sqlite")).await;
    store
        .record_agent_provider_gap(&AgentProviderGapV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: interaction_binding().interaction_session_id,
            runtime: runtime(1),
            requested_after_sequence: 0,
            dropped_through_sequence: 3,
            observed_at_ms: 130,
        })
        .await
        .unwrap();
    assert!(!tail(&store).await.binding.history_complete);
    let receipt = store
        .apply_agent_provider_event(&provider_event(4, vec![settle()]))
        .await
        .unwrap();
    assert!(!receipt.timeline_changed);
    assert!(!tail(&store).await.binding.history_complete);
}

#[tokio::test]
async fn hydration_and_settling_seek_boundaries_in_the_current_epoch_after_upgrade() {
    use crate::agent_history_index::BOUNDARIES;
    use sqlx::Row;

    let root = TempDir::new().unwrap();
    let path = root.path().join("boundaries.sqlite");
    let binding = AgentInteractionBindingV1 {
        provider_conversation_ref: None,
        history_complete: false,
        ..interaction_binding()
    };
    let sid = &binding.interaction_session_id;
    let store = provision_with_binding(&path, binding.clone()).await;
    sqlx::raw_sql(
        "DROP TABLE agent_history_index;
         UPDATE store_metadata SET schema_version = 131;",
    )
    .execute(&store.pool)
    .await
    .unwrap();
    let insert = async |store: &SqliteDomainStore, epoch: &str, seq: i64, body: &str| {
        sqlx::query(
            "INSERT INTO agent_timeline_rows
                (interaction_session_id, timeline_epoch, sequence, item_id, body_json, created_at_ms)
             VALUES (?1, ?2, ?3, ?2 || '-' || ?3, ?4, 100)",
        )
        .bind(sid.as_str())
        .bind(epoch)
        .bind(seq)
        .bind(body)
        .execute(&store.pool)
        .await
        .unwrap();
    };
    let epoch = binding.timeline_epoch.as_str();
    let gap = history_boundary_item(PROVIDER_HISTORY_TRUNCATED_BOUNDARY_V1, 1);
    insert(
        &store,
        "earlier",
        1,
        &serde_json::to_string(&gap.body).unwrap(),
    )
    .await;
    insert(&store, epoch, 1, "{").await;
    store.close().await;

    let store = SqliteDomainStore::open(&path).await.unwrap();
    let plan = sqlx::query(sqlx::AssertSqlSafe(format!(
        "EXPLAIN QUERY PLAN {BOUNDARIES}"
    )))
    .bind(sid.as_str())
    .bind(epoch)
    .fetch_all(&store.pool)
    .await
    .unwrap();
    let details: Vec<String> = plan.iter().map(|row| row.get("detail")).collect();
    for seek in [
        "SEARCH i USING PRIMARY KEY (interaction_session_id=? AND timeline_epoch=?)",
        "SEARCH r USING INDEX sqlite_autoindex_agent_timeline_rows_1 (interaction_session_id=? AND timeline_epoch=? AND sequence=?)",
        "timeline_epoch=? AND sequence>?)",
    ] {
        assert!(
            details.iter().any(|step| step.contains(seek)),
            "{details:?}"
        );
    }

    insert(&store, epoch, 2, "{").await;
    assert!(matches!(
        store.agent_history_hydration_authority(sid).await,
        Err(DomainStoreErrorV1::IdentityConflict { .. })
    ));
    commit(&store, 1, vec![settle()]).await;
    assert!(
        store
            .agent_interaction(sid)
            .await
            .unwrap()
            .unwrap()
            .history_complete
    );

    commit(
        &store,
        2,
        vec![
            boundary(PROVIDER_COMPACTION_HISTORY_BOUNDARY_V1),
            boundary(PROVIDER_HISTORY_TRUNCATED_BOUNDARY_V1),
            settle(),
        ],
    )
    .await;
    let authority = store.agent_history_hydration_authority(sid).await.unwrap();
    assert!(!authority.binding.history_complete);
    assert_eq!(
        authority.disposition,
        AgentHistoryHydrationDispositionV1::KnownGap
    );
}

#[tokio::test]
async fn a_partial_history_index_resumes_and_includes_a_gap_appended_during_the_build() {
    use crate::agent_history_index::{BOUNDARIES, extend};

    let root = TempDir::new().unwrap();
    let path = root.path().join("partial.sqlite");
    let binding = AgentInteractionBindingV1 {
        provider_conversation_ref: None,
        history_complete: false,
        ..interaction_binding()
    };
    let sid = &binding.interaction_session_id;
    let epoch = binding.timeline_epoch.as_str();
    let store = provision_with_binding(&path, binding.clone()).await;
    commit(
        &store,
        1,
        vec![boundary(PROVIDER_COMPACTION_HISTORY_BOUNDARY_V1)],
    )
    .await;
    sqlx::query(
        "WITH RECURSIVE rows(n) AS (VALUES (2) UNION ALL SELECT n + 1 FROM rows WHERE n < 1200)
         INSERT INTO agent_timeline_rows
            (interaction_session_id, timeline_epoch, sequence, item_id, body_json, created_at_ms)
         SELECT ?1, ?2, n, 'row-' || n, '{}', 100 FROM rows",
    )
    .bind(sid.as_str())
    .bind(epoch)
    .execute(&store.pool)
    .await
    .unwrap();

    let known_gap = async |store: &SqliteDomainStore| {
        assert_eq!(
            store
                .agent_history_hydration_authority(sid)
                .await
                .unwrap()
                .disposition,
            AgentHistoryHydrationDispositionV1::KnownGap
        );
    };
    known_gap(&store).await;
    assert_eq!(
        extend(&store.pool, sid, epoch, 1200).await.unwrap(),
        Some(512)
    );
    let through = async |store: &SqliteDomainStore| {
        sqlx::query_scalar::<_, i64>("SELECT MAX(sequence) FROM agent_history_index")
            .fetch_one(&store.pool)
            .await
            .unwrap()
    };
    assert_eq!(through(&store).await, 512);
    commit(
        &store,
        2,
        vec![boundary(PROVIDER_HISTORY_TRUNCATED_BOUNDARY_V1)],
    )
    .await;
    store.close().await;

    let store = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(through(&store).await, 512);
    let boundaries = async || {
        sqlx::query_scalar::<_, String>(BOUNDARIES)
            .bind(sid.as_str())
            .bind(epoch)
            .fetch_all(&store.pool)
            .await
            .unwrap()
    };
    let partial = boundaries().await;
    assert_eq!(partial.len(), 2);
    commit(&store, 3, vec![settle()]).await;
    assert_eq!(through(&store).await, 1201);
    assert_eq!(boundaries().await, partial);
    known_gap(&store).await;
}

#[tokio::test]
async fn latest_turn_compares_time_then_rowid_across_batches_epochs_and_the_unindexed_tail() {
    use crate::agent_history_index::extend;

    let root = TempDir::new().unwrap();
    let store = moved_into_chat(&root).await;
    let binding = interaction_binding();
    let sid = &binding.interaction_session_id;
    let epoch = binding.timeline_epoch.as_str();
    let insert = async |era: &str, seq: i64, id: &str, state: &str, time: i64| {
        sqlx::query(
            "INSERT INTO agent_timeline_rows
                (interaction_session_id, timeline_epoch, sequence, item_id, body_json, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, json_object('type','lifecycle','state',?5), ?6)",
        )
        .bind(sid.as_str())
        .bind(era)
        .bind(seq)
        .bind(id)
        .bind(state)
        .bind(time)
        .execute(&store.pool)
        .await
        .unwrap();
    };
    let latest = async |expected: &str| {
        let summary = store.agent_chat_turn_summary(sid).await.unwrap();
        assert_eq!(summary.latest_turn_item_id.as_deref(), Some(expected));
        assert!(summary.has_completed_turn);
    };

    insert(epoch, 1, "first", "turn_completed", 50).await;
    insert(epoch, 2, "tie", "turn_failed", 50).await;
    insert(epoch, 3, "later-row", "turn_started", 10).await;
    insert(epoch, 4, "exit", "session_exited", 100).await;
    latest("tie").await;
    assert_eq!(extend(&store.pool, sid, epoch, 4).await.unwrap(), Some(4));
    latest("tie").await;
    insert("other", 1, "other-turn", "turn_canceled", 60).await;
    latest("other-turn").await;
    assert_eq!(extend(&store.pool, sid, "other", 1).await.unwrap(), Some(1));
    insert(epoch, 5, "older", "turn_completed", 55).await;
    latest("other-turn").await;
    insert(epoch, 6, "new-tie", "turn_started", 60).await;
    latest("new-tie").await;
    assert_eq!(extend(&store.pool, sid, epoch, 6).await.unwrap(), Some(6));
    latest("new-tie").await;
}

pub(super) async fn seed_large_history(store: &SqliteDomainStore) {
    for event in 1..=9 {
        let messages = (0..64)
            .map(|n| {
                message(
                    &format!("old-{event}-{n}"),
                    AgentTimelineMessageRoleV1::Assistant,
                )
            })
            .collect();
        commit(store, event, messages).await;
    }
}

#[tokio::test]
async fn queued_background_batches_yield_until_the_last_list_reader_leaves() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use std::task::{Context, Wake, Waker};

    #[derive(Default)]
    struct Woken(AtomicBool);
    impl Wake for Woken {
        fn wake(self: Arc<Self>) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    let root = TempDir::new().unwrap();
    let store = moved_into_chat(&root).await;
    let woken = Arc::new(Woken::default());
    let waker = Waker::from(woken.clone());
    let mut context = Context::from_waker(&waker);
    let busy = store.history_batches.acquire_many(2).await.unwrap();
    let check = store.background_history_slot(&store.history_batches);
    tokio::pin!(check);
    assert!(check.as_mut().poll(&mut context).is_pending());

    // Both lists start after the check is queued. It must release its
    // permit until both leave. A small attachment can still proceed.
    let first = store.reading_agent_list();
    let second = store.reading_agent_list();
    drop(busy);
    for reader in [first, second] {
        assert!(check.as_mut().poll(&mut context).is_pending());
        assert!(store.history_batches.try_acquire_many(2).is_ok());
        woken.0.store(false, Ordering::SeqCst);
        drop(reader);
    }
    // Ready on the very next poll, without waiting for the fallback timer.
    assert!(woken.0.load(Ordering::SeqCst));
    assert!(check.poll(&mut context).is_ready());
}

#[tokio::test]
async fn continuous_list_readers_cannot_strand_a_history_check() {
    use std::time::Duration;

    let root = TempDir::new().unwrap();
    let store = moved_into_chat(&root).await;
    seed_large_history(&store).await;
    let _reader = store.reading_agent_list();
    let (done, notified) = tokio::sync::oneshot::channel();
    let receipt = store
        .apply_agent_provider_event_observed(
            &provider_event(10, vec![settle()]),
            Some(Box::new(move |cursor| done.send(cursor).unwrap())),
        )
        .await
        .unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(15), notified)
            .await
            .unwrap()
            .unwrap(),
        receipt.timeline_cursor
    );
    assert!(tail(&store).await.binding.history_complete);

    // A small synchronous attachment can take its batch straight away.
    commit(
        &store,
        11,
        vec![message("new", AgentTimelineMessageRoleV1::Assistant)],
    )
    .await;
    tokio::time::timeout(Duration::from_secs(2), commit(&store, 12, vec![settle()]))
        .await
        .unwrap();
}

#[tokio::test]
async fn attachment_returns_before_verification_but_only_the_same_runtime_can_finish() {
    use std::time::Duration;

    for replace in [false, true] {
        let root = TempDir::new().unwrap();
        let store = provision_with_binding(
            &root.path().join("attach.sqlite"),
            AgentInteractionBindingV1 {
                provider_conversation_ref: None,
                ..interaction_binding()
            },
        )
        .await;
        seed_large_history(&store).await;
        let held = store.history_batches.acquire_many(2).await.unwrap();
        let (done, notified) = tokio::sync::oneshot::channel();
        let event = provider_event(10, vec![settle()]);
        let receipt = tokio::time::timeout(
            Duration::from_secs(3),
            store.apply_agent_provider_event_observed(
                &event,
                Some(Box::new(move |cursor| {
                    let _ = done.send(cursor);
                })),
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(!receipt.timeline_changed);
        assert!(tail(&store).await.binding.history_complete);
        assert!(continuation(&store).await.is_none());

        commit(
            &store,
            11,
            vec![AgentTimelineMutationV1::EstablishProviderConversation {
                provider_conversation_ref: "conversation-1".into(),
                established_at_ms: 160,
            }],
        )
        .await;
        if replace {
            store
                .replace_agent_interaction_runtime(&replacement(1, 2, 2, 200))
                .await
                .unwrap();
        }
        drop(held);
        let notification = tokio::time::timeout(Duration::from_secs(3), notified)
            .await
            .unwrap();
        if replace {
            assert!(notification.is_err());
        } else {
            assert_eq!(notification.unwrap(), receipt.timeline_cursor);
        }
        if !replace {
            let _held = store.history_batches.acquire_many(2).await.unwrap();
            tokio::time::timeout(Duration::from_secs(3), commit(&store, 12, vec![settle()]))
                .await
                .unwrap();
            assert!(continuation(&store).await.is_some());
        }
    }
}

#[tokio::test]
async fn cold_history_reads_leave_the_writer_free_for_input() {
    use dure_app::AgentQueuedTurnStore;
    use std::time::Duration;

    let root = TempDir::new().unwrap();
    let store = moved_into_chat(&root).await;
    let binding = interaction_binding();
    seed_large_history(&store).await;

    // Stop inside the first batch, after the short tail lookup. A second
    // connection with no busy timeout must be able to queue input immediately.
    let reader = store.contending_writer(&[]).await;
    let writer = store.contending_writer(&[]).await;
    let (paused, scanning) = tokio::sync::oneshot::channel();
    let (resume, resumed) = std::sync::mpsc::channel();
    let mut paused = Some(paused);
    reader
        .pool
        .acquire()
        .await
        .unwrap()
        .lock_handle()
        .await
        .unwrap()
        .set_progress_handler(5000, move || {
            if let Some(paused) = paused.take() {
                let _ = paused.send(());
                return resumed.recv_timeout(Duration::from_secs(10)).is_ok();
            }
            true
        });
    let (done, notified) = tokio::sync::oneshot::channel();
    let receipt = reader
        .apply_agent_provider_event_observed(
            &provider_event(10, vec![settle()]),
            Some(Box::new(move |cursor| {
                let _ = done.send(cursor);
            })),
        )
        .await
        .unwrap();
    assert_eq!(receipt.timeline_cursor.sequence, 576);
    tokio::time::timeout(Duration::from_secs(3), scanning)
        .await
        .unwrap()
        .unwrap();
    writer
        .enqueue_agent_turn(&start_turn(), None)
        .await
        .unwrap();

    // Another recovery publishes the same first batch. The paused reader
    // must still cover its original tail, leaving a new gap for settlement.
    assert_eq!(
        crate::agent_history_index::extend(
            &writer.pool,
            &binding.interaction_session_id,
            binding.timeline_epoch.as_str(),
            576,
        )
        .await
        .unwrap(),
        Some(512)
    );
    commit(
        &writer,
        11,
        vec![boundary(PROVIDER_HISTORY_TRUNCATED_BOUNDARY_V1)],
    )
    .await;
    resume.send(()).unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(3), notified)
            .await
            .unwrap()
            .unwrap()
            .sequence,
        578
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT MAX(sequence) FROM agent_history_index")
            .fetch_one(&store.pool)
            .await
            .unwrap(),
        576
    );
    assert!(!tail(&store).await.binding.history_complete);
    commit(&store, 12, vec![settle()]).await;
    let page = tail(&store).await;
    assert!(!page.binding.history_complete);
    assert_eq!(page.queued_inputs.inputs.len(), 1);
    assert_eq!(page.queued_inputs.inputs[0].preview, start_turn().input);
}

#[tokio::test]
async fn history_retries_after_the_writer_outlasts_the_busy_budget() {
    use std::time::Duration;
    let root = TempDir::new().unwrap();
    let store = moved_into_chat(&root).await;
    seed_large_history(&store).await;
    let reader = store.contending_writer(&[]).await;
    let held = store.history_batches.acquire_many(2).await.unwrap();
    let (done, notified) = tokio::sync::oneshot::channel();
    reader
        .apply_agent_provider_event_observed(
            &provider_event(10, vec![settle()]),
            Some(Box::new(move |cursor| done.send(cursor).unwrap())),
        )
        .await
        .unwrap();
    let lock = store.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    // The scan can read, but the zero-timeout writer has no retries.
    let (read, scanning) = tokio::sync::oneshot::channel();
    let mut read = Some(read);
    reader
        .pool
        .acquire()
        .await
        .unwrap()
        .lock_handle()
        .await
        .unwrap()
        .set_progress_handler(5000, move || {
            if let Some(start) = read.take() {
                let _ = start.send(());
            }
            true
        });
    drop(held);
    tokio::time::timeout(Duration::from_secs(3), scanning)
        .await
        .unwrap()
        .unwrap();
    // Acquiring both permits proves the failed batch has returned.
    let permits = store.history_batches.acquire_many(2).await.unwrap();
    assert!(!tail(&store).await.binding.history_complete);
    lock.rollback().await.unwrap();
    drop(permits);
    tokio::time::timeout(Duration::from_secs(5), notified)
        .await
        .unwrap()
        .unwrap();
    assert!(tail(&store).await.binding.history_complete);
}

#[tokio::test]
async fn unreadable_boundary_finishes_the_check_without_claiming_complete_history() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("unreadable.sqlite")).await;
    seed_large_history(&store).await;
    sqlx::query(r#"UPDATE agent_timeline_rows SET body_json = '{"type":"history_boundary"}' WHERE sequence = 1"#)
        .execute(&store.pool).await.unwrap();
    let (done, notified) = tokio::sync::oneshot::channel();
    store
        .apply_agent_provider_event_observed(
            &provider_event(10, vec![settle()]),
            Some(Box::new(move |_| done.send(()).unwrap())),
        )
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(3), notified)
        .await
        .unwrap()
        .unwrap();
    let binding = store
        .agent_interaction(&interaction_binding().interaction_session_id)
        .await
        .unwrap()
        .unwrap();
    assert!(!binding.history_complete);
    assert!(!store.history_checks.contains(&binding));
    commit(&store, 11, vec![settle()]).await;
    assert!(
        !store
            .agent_interaction(&binding.interaction_session_id)
            .await
            .unwrap()
            .unwrap()
            .history_complete
    );
}
