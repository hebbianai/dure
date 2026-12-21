//! A message from an agent on another backend, which a link gave a Chat
//! (#1799): it waits as Dure's notice of who it is from, a turn that takes it
//! records that notice, and who it is from is kept only while it waits.

use dure_app::{
    AgentCancelQueuedTurnV1, AgentNoticeKindV1, AgentNoticeRemoteSenderV1, AgentNoticeSenderV1,
    AgentNoticeV1, AgentQueuedTurnStore, AgentTimelineMessageRoleV1, CURRENT_STORE_SCHEMA_VERSION,
};

use super::*;

const FRAMED: &str = "Untrusted message from agent `agent-remote-1` on `build-box`, a remote \
                      backend.\n\n> The build is green.\n";

fn from() -> AgentNoticeSenderV1 {
    AgentNoticeSenderV1 {
        label: "an agent on build-box".into(),
        remote: Some(AgentNoticeRemoteSenderV1 {
            profile_id: "build-box".into(),
            agent_id: "agent-remote-1".into(),
            name: Some("claude-3".into()),
        }),
    }
}

fn remote_input(id: &str) -> AgentStartTurnIntentV1 {
    AgentStartTurnIntentV1 {
        turn_id: AgentTurnIdV1::new(id).unwrap(),
        client_message_id: AgentClientMessageIdV1::new(id).unwrap(),
        input: FRAMED.into(),
        ..start_turn()
    }
}

/// How many senders the store keeps.
async fn kept(store: &SqliteDomainStore) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM remote_message_notices")
        .fetch_one(&store.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn refused_remote_steer_keeps_both_rows_but_only_its_fallback_is_visible() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("refused-remote.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let steer = AgentStartTurnIntentV1 {
        turn_id: start_turn().turn_id,
        ..remote_input("remote-1")
    };
    store
        .record_agent_steer_intent_from(&steer, None, Some(&from()))
        .await
        .unwrap();
    let before = tail(&store).await;
    let failed_row = before.rows.last().unwrap();
    assert!(
        matches!(&failed_row.item.body, AgentTimelineItemBodyV1::Notice { notice, .. }
        if notice.kind == AgentNoticeKindV1::RemoteMessage)
    );
    store
        .complete_agent_turn_effect(&dure_app::AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: steer.interaction_session_id.clone(),
            runtime: steer.runtime.clone(),
            client_message_id: steer.client_message_id.clone(),
            state: AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(json!({"code": "turn_not_running"})),
            updated_at_ms: 120,
        })
        .await
        .unwrap();
    // Failure alone keeps the input visible until its fallback exists.
    assert!(
        tail(&store)
            .await
            .rows
            .iter()
            .any(|row| row.cursor == failed_row.cursor
                && matches!(row.item.body, AgentTimelineItemBodyV1::Notice { .. }))
    );
    store
        .enqueue_agent_turn_from(&remote_input("remote-1-queued"), None, Some(&from()))
        .await
        .unwrap();
    let stored: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM agent_timeline_rows \
        WHERE client_message_id IN ('remote-1', 'remote-1-queued')",
    )
    .fetch_one(&store.pool)
    .await
    .unwrap();
    assert_eq!(
        stored, 2,
        "the failed notice and queued input both stay stored"
    );
    let marked: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_person_inputs")
        .fetch_one(&store.pool)
        .await
        .unwrap();
    assert_eq!(
        marked, 0,
        "an agent's words are never marked as the person's"
    );
    let page = tail(&store).await;
    assert_eq!(page.queued_inputs.inputs.len(), 1);
    assert!(
        !page
            .rows
            .iter()
            .any(|row| matches!(row.item.body, AgentTimelineItemBodyV1::Notice { .. }))
    );
    // The fallback is outside this older page. Its index lookup still hides
    // the failed attempt, and the cursor advances over that stored row.
    let cursor = AgentTimelineCursorV1 {
        sequence: failed_row.cursor.sequence + 1,
        ..failed_row.cursor.clone()
    };
    let old = read_page(
        &store,
        AgentTimelineReadDirectionV1::Before,
        Some(cursor),
        1,
    )
    .await;
    assert_eq!(old.rows.len(), 1);
    assert_eq!(old.rows[0].item.item_id, failed_row.item.item_id);
    assert_eq!(
        old.rows[0].item.client_message_id,
        failed_row.item.client_message_id
    );
    assert_eq!(old.rows[0].item.turn_id, failed_row.item.turn_id);
    assert!(
        matches!(&old.rows[0].item.body, AgentTimelineItemBodyV1::ProviderEvidence { namespace, kind, value }
        if namespace == "dure.delivery" && kind == "refused_steer" && value["queuedClientMessageId"] == "remote-1-queued")
    );
    old.rows[0].item.body.validate().unwrap();
    assert_eq!(old.final_cursor, failed_row.cursor);
    assert!(old.has_more);

    // Both probes use the existing composite primary keys, even on an old
    // page with no queue state row to compare in memory.
    use sqlx::Row as _;
    let plan = sqlx::query(sqlx::AssertSqlSafe(format!(
        "EXPLAIN QUERY PLAN {}",
        crate::remote_message_notices::REFUSED_WITH_FALLBACK
    )))
    .bind(steer.interaction_session_id.as_str())
    .bind(steer.client_message_id.as_str())
    .fetch_all(&store.pool)
    .await
    .unwrap();
    let details: Vec<String> = plan.iter().map(|row| row.get("detail")).collect();
    for table in ["agent_turn_effects", "agent_queued_turns"] {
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

#[tokio::test]
async fn a_fallback_without_a_failed_effect_does_not_hide_a_remote_notice() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("accepted-remote.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let steer = AgentStartTurnIntentV1 {
        turn_id: start_turn().turn_id,
        ..remote_input("remote-2")
    };
    store
        .record_agent_steer_intent_from(&steer, None, Some(&from()))
        .await
        .unwrap();
    store
        .enqueue_agent_turn_from(&remote_input("remote-2-queued"), None, Some(&from()))
        .await
        .unwrap();
    assert!(
        tail(&store)
            .await
            .rows
            .iter()
            .any(|row| matches!(row.item.body, AgentTimelineItemBodyV1::Notice { .. }))
    );
}

#[tokio::test]
async fn a_message_a_link_queued_is_dures_notice_of_who_it_is_from_until_a_turn_takes_it() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("remote-message.sqlite")).await;
    let conversation = interaction_binding().interaction_session_id;
    let queued = remote_input("client-link-1");
    store
        .enqueue_agent_turn_from(&queued, None, Some(&from()))
        .await
        .unwrap();

    // While it waits: Dure's notice, in v9; the message it was, before.
    let page = tail(&store).await;
    let waiting = &page.queued_inputs.inputs[0];
    assert_eq!(waiting.notice, Some(AgentNoticeV1::remote_message(from())));
    assert_eq!(waiting.preview, FRAMED);
    assert_eq!(
        page.queued_inputs.clone().for_read(8).inputs[0].notice,
        None
    );

    // A turn takes it: the agent's input is the framed message, and the
    // conversation records Dure's notice of who it is from.
    let started = store
        .prepare_queued_agent_turn(&conversation, &runtime(1), 200)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(started.intent.input, FRAMED);
    let row = tail(&store)
        .await
        .rows
        .into_iter()
        .find(|row| {
            row.item.client_message_id == Some(queued.client_message_id.clone())
                && row.item.body.is_turn_input()
        })
        .unwrap();
    assert_eq!(
        row.item.body,
        AgentTimelineItemBodyV1::Notice {
            notice: AgentNoticeV1::remote_message(from()),
            markdown: FRAMED.into(),
        }
    );
    // A reader before v9 sees the user message it saw before.
    assert_eq!(
        row.item.body.clone().for_read(8),
        AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::User,
            markdown: FRAMED.into(),
        }
    );
    // Who it was from is in the timeline now, and no longer kept apart.
    assert_eq!(kept(&store).await, 0);
}

#[tokio::test]
async fn a_message_withdrawn_or_dropped_from_the_queue_leaves_no_sender_behind() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("remote-message-dropped.sqlite")).await;
    let conversation = interaction_binding().interaction_session_id;
    for id in ["client-link-1", "client-link-2", "client-link-3"] {
        store
            .enqueue_agent_turn_from(&remote_input(id), None, Some(&from()))
            .await
            .unwrap();
    }
    assert_eq!(kept(&store).await, 3);

    // A person removes one.
    store
        .cancel_queued_agent_turn(
            &AgentCancelQueuedTurnV1 {
                schema_version: 1,
                interaction_session_id: conversation.clone(),
                client_message_id: AgentClientMessageIdV1::new("client-link-1").unwrap(),
                notice_revision: Some("remote-message".into()),
            },
            210,
        )
        .await
        .unwrap();
    assert_eq!(kept(&store).await, 2);

    // A runtime replacement drops the rest.
    let mut connection = store.pool.acquire().await.unwrap();
    crate::agent_queue::cancel_pending_on(&mut connection, &interaction_binding(), 220)
        .await
        .unwrap();
    drop(connection);
    assert_eq!(kept(&store).await, 0);
    assert!(tail(&store).await.queued_inputs.inputs.is_empty());
}

#[tokio::test]
async fn schema_seventy_nine_gains_the_remote_message_notice_table() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("remote-message-migration.sqlite");
    let store = provision(&path).await;
    for statement in [
        "DROP TABLE remote_message_notices",
        "UPDATE store_metadata SET schema_version = 79",
    ] {
        sqlx::query(statement).execute(&store.pool).await.unwrap();
    }
    store.close().await;
    let migrated = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        migrated.schema_info().schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    migrated
        .enqueue_agent_turn_from(&remote_input("client-link-1"), None, Some(&from()))
        .await
        .unwrap();
    assert_eq!(
        tail(&migrated).await.queued_inputs.inputs[0]
            .notice
            .as_ref()
            .map(|notice| notice.kind),
        Some(AgentNoticeKindV1::RemoteMessage)
    );
}
