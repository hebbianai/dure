//! A message from an agent on another backend, which a link gave a Chat
//! (#1799): it waits as Dure's notice of who it is from, a turn that takes it
//! records that notice, and who it is from is kept only while it waits. A
//! notice a newer Dure wrote, in the timeline or waiting, never makes a page
//! unreadable, and its row stays as that Dure wrote it; the two kinds older
//! backends know are stored as they read them (#2790).

use dure_app::{
    AgentCancelQueuedTurnV1, AgentNoticeKindV1, AgentNoticeRemoteSenderV1, AgentNoticeSenderV1,
    AgentNoticeV1, AgentQueuedTurnStore, AgentTimelineMessageRoleV1, AgentTurnFailureReasonV1,
    CURRENT_STORE_SCHEMA_VERSION,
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
        .record_agent_steer_intent_from(&steer, None, Some(&AgentNoticeV1::remote_message(from())))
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
        .enqueue_agent_turn_from(
            &remote_input("remote-1-queued"),
            None,
            Some(&AgentNoticeV1::remote_message(from())),
        )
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
    .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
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
        .record_agent_steer_intent_from(&steer, None, Some(&AgentNoticeV1::remote_message(from())))
        .await
        .unwrap();
    // The current writer rejects a second ID while the original is
    // prepared. Recreate an older writer's copy to test the reader.
    let copy = remote_input("remote-2-queued");
    let notice = AgentNoticeV1::remote_message(from());
    assert!(
        store
            .enqueue_agent_turn_from(&copy, None, Some(&notice))
            .await
            .is_err()
    );
    let mut tx = store.pool.begin().await.unwrap();
    crate::agent_queue::record_state_on(
        &mut tx,
        &interaction_binding(),
        &copy,
        dure_app::AgentQueuedTurnStateV1::Queued,
        copy.requested_at_ms,
    )
    .await
    .unwrap();
    crate::remote_message_notices::put_on(
        &mut tx,
        &copy.interaction_session_id,
        &copy.client_message_id,
        &notice,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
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
        .enqueue_agent_turn_from(&queued, None, Some(&AgentNoticeV1::remote_message(from())))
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
            .enqueue_agent_turn_from(
                &remote_input(id),
                None,
                Some(&AgentNoticeV1::remote_message(from())),
            )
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
        .enqueue_agent_turn_from(
            &remote_input("client-link-1"),
            None,
            Some(&AgentNoticeV1::remote_message(from())),
        )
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

/// The notice row of the turn `input` started, as stored.
async fn stored_notice(store: &SqliteDomainStore, input: &str) -> String {
    sqlx::query_scalar(
        "SELECT body_json FROM agent_timeline_rows WHERE client_message_id = ?1 \
         AND json_extract(body_json, '$.type') = 'notice'",
    )
    .bind(input)
    .fetch_one(&store.pool)
    .await
    .unwrap()
}

/// Puts `notice` in the stored notice row of the turn `input` started, as
/// another version of Dure would have written it.
async fn store_notice_as(store: &SqliteDomainStore, input: &str, notice: serde_json::Value) {
    let mut body: serde_json::Value =
        serde_json::from_str(&stored_notice(store, input).await).unwrap();
    body["notice"] = notice;
    sqlx::query(
        "UPDATE agent_timeline_rows SET body_json = ?1 WHERE client_message_id = ?2 \
         AND json_extract(body_json, '$.type') = 'notice'",
    )
    .bind(body.to_string())
    .bind(input)
    .execute(&store.pool)
    .await
    .unwrap();
}

/// Starts the turn the queued input `id` is, a link's message from `from()`,
/// and ends it, as provider event `sequence`.
async fn take_remote_message(store: &SqliteDomainStore, id: &str, sequence: i64) {
    store
        .enqueue_agent_turn_from(
            &remote_input(id),
            None,
            Some(&AgentNoticeV1::remote_message(from())),
        )
        .await
        .unwrap();
    take(store, id, sequence).await;
}

/// Starts the turn the queued input `id` is and ends it, as provider event
/// `sequence`.
async fn take(store: &SqliteDomainStore, id: &str, sequence: i64) {
    store
        .prepare_queued_agent_turn(
            &interaction_binding().interaction_session_id,
            &runtime(1),
            200,
        )
        .await
        .unwrap()
        .unwrap();
    store
        .apply_agent_provider_event(&provider_event(
            sequence,
            vec![AgentTimelineMutationV1::Append {
                item: AgentTimelineItemDraftV1 {
                    item_id: AgentTimelineItemIdV1::new(format!("{id}-completed")).unwrap(),
                    turn_id: Some(AgentTurnIdV1::new(id).unwrap()),
                    client_message_id: Some(AgentClientMessageIdV1::new(id).unwrap()),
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

fn notice_of<'a>(
    page: &'a dure_app::AgentTimelinePageV1,
    input: &str,
) -> &'a AgentTimelineItemBodyV1 {
    &page
        .rows
        .iter()
        .find(|row| {
            row.item
                .client_message_id
                .as_ref()
                .is_some_and(|id| id.as_str() == input)
                && row.item.body.is_turn_input()
        })
        .unwrap()
        .item
        .body
}

/// A page that holds a notice of a kind a newer Dure wrote reads, with the
/// rows beside it: the notice by its summary from v10, the message it was
/// before. Its row is the same after the page was read and the Chat went on.
#[tokio::test]
async fn a_notice_a_newer_dure_wrote_reads_by_its_summary_and_its_row_is_never_rewritten() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("later-notice.sqlite")).await;
    for (sequence, id) in [
        (1, "client-link-1"),
        (2, "client-link-2"),
        (3, "client-link-3"),
    ] {
        take_remote_message(&store, id, sequence).await;
    }
    store_notice_as(
        &store,
        "client-link-2",
        json!({
            "kind": "a_later_kind",
            "parts": [],
            "revision": "later-1",
            "colour": "teal",
            "summary": "Something a later Dure says."
        }),
    )
    .await;
    let written = stored_notice(&store, "client-link-2").await;

    let page = tail(&store).await;
    let AgentTimelineItemBodyV1::Notice { notice, markdown } = notice_of(&page, "client-link-2")
    else {
        panic!("a later notice reads as a notice");
    };
    assert_eq!(notice.kind, AgentNoticeKindV1::Unknown);
    assert_eq!(
        notice.summary.as_deref(),
        Some("Something a later Dure says.")
    );
    assert_eq!(markdown, FRAMED);
    for neighbour in ["client-link-1", "client-link-3"] {
        assert_eq!(
            notice_of(&page, neighbour),
            &AgentTimelineItemBodyV1::Notice {
                notice: AgentNoticeV1::remote_message(from()),
                markdown: FRAMED.into(),
            }
        );
    }
    let later = notice_of(&page, "client-link-2").clone();
    let AgentTimelineItemBodyV1::Notice { notice, .. } = later.clone().for_read(10) else {
        panic!("v10 reads a later notice by its summary");
    };
    assert_eq!(
        notice.summary.as_deref(),
        Some("Something a later Dure says.")
    );
    assert_eq!(
        later.for_read(9),
        AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::User,
            markdown: FRAMED.into(),
        }
    );

    // The Chat goes on: another turn, and an account move waiting.
    take_remote_message(&store, "client-link-4", 4).await;
    store
        .enqueue_agent_turn_from(
            &remote_input("client-link-5"),
            None,
            Some(&AgentNoticeV1::account_move(
                AgentTurnFailureReasonV1::UsageLimit,
            )),
        )
        .await
        .unwrap();
    let page = tail(&store).await;
    assert_eq!(
        page.queued_inputs.inputs[0].notice,
        Some(AgentNoticeV1::account_move(
            AgentTurnFailureReasonV1::UsageLimit
        ))
    );
    assert!(matches!(
        notice_of(&page, "client-link-2"),
        AgentTimelineItemBodyV1::Notice { notice, .. } if notice.kind == AgentNoticeKindV1::Unknown
    ));
    assert_eq!(stored_notice(&store, "client-link-2").await, written);
}

/// Today's two kinds, stored without a summary, read as they did in v9 and
/// below, and with the summary of their kind from v10; a waiting message
/// stored as its sender reads as the notice it is.
#[tokio::test]
async fn todays_notices_and_waiting_senders_read_with_a_summary_of_their_kind() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("todays-notices.sqlite")).await;
    take_remote_message(&store, "client-link-1", 1).await;
    let today = json!({
        "kind": "remote_message",
        "parts": [],
        "revision": "remote-message",
        "sender": serde_json::to_value(from()).unwrap(),
    });
    store_notice_as(&store, "client-link-1", today).await;
    take_remote_message(&store, "client-link-2", 2).await;
    let child = json!({
        "kind": "child_results",
        "parts": [{"agentId": "agent-2", "name": "work-2", "outcome": "turn_completed"}],
        "revision": "3f2a",
    });
    store_notice_as(&store, "client-link-2", child).await;
    store
        .enqueue_agent_turn_from(&remote_input("client-link-3"), None, None)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO remote_message_notices (interaction_session_id, client_message_id, \
         record_json) VALUES (?1, ?2, ?3)",
    )
    .bind(interaction_binding().interaction_session_id.as_str())
    .bind("client-link-3")
    .bind(serde_json::to_string(&from()).unwrap())
    .execute(&store.pool)
    .await
    .unwrap();

    let page = tail(&store).await;
    let summary =
        |input: &str, version: u16| match notice_of(&page, input).clone().for_read(version) {
            AgentTimelineItemBodyV1::Notice { notice, .. } => notice.summary,
            other => panic!("{input} reads as {other:?}"),
        };
    assert_eq!(summary("client-link-1", 9), None);
    assert_eq!(
        summary("client-link-1", 10).as_deref(),
        Some("A message from an agent on build-box.")
    );
    assert_eq!(summary("client-link-2", 8), None);
    assert_eq!(
        summary("client-link-2", 10).as_deref(),
        Some("work-2 reported back.")
    );
    let waiting = page.queued_inputs.inputs[0].notice.clone().unwrap();
    assert_eq!(waiting, AgentNoticeV1::remote_message(from()));
    assert_eq!(
        page.queued_inputs.clone().for_read(9).inputs[0]
            .notice
            .as_ref()
            .map(|notice| notice.summary.clone()),
        Some(None)
    );
}

/// A waiting notice a newer Dure wrote shows by its summary; the turn that
/// takes it records the input it is, never the notice this version read.
#[tokio::test]
async fn a_waiting_notice_a_newer_dure_wrote_is_taken_as_its_input() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("later-waiting.sqlite")).await;
    store
        .enqueue_agent_turn_from(&remote_input("client-link-1"), None, None)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO remote_message_notices (interaction_session_id, client_message_id, \
         record_json) VALUES (?1, ?2, ?3)",
    )
    .bind(interaction_binding().interaction_session_id.as_str())
    .bind("client-link-1")
    .bind(r#"{"kind":"a_later_kind","parts":[],"revision":"later-1","summary":"Later."}"#)
    .execute(&store.pool)
    .await
    .unwrap();
    let waiting = tail(&store).await.queued_inputs.inputs[0]
        .notice
        .clone()
        .unwrap();
    assert_eq!(waiting.kind, AgentNoticeKindV1::Unknown);
    assert_eq!(waiting.summary.as_deref(), Some("Later."));

    store
        .prepare_queued_agent_turn(
            &interaction_binding().interaction_session_id,
            &runtime(1),
            200,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        notice_of(&tail(&store).await, "client-link-1"),
        &AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::User,
            markdown: FRAMED.into(),
        }
    );
    assert_eq!(kept(&store).await, 0);
}

/// Dure's notice as backends out today read it (main before #2790): strict,
/// of the two kinds they know. Its parts and sender are today's types.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[allow(dead_code)]
struct ReleasedNotice {
    kind: ReleasedKind,
    parts: Vec<dure_app::AgentNoticePartV1>,
    revision: String,
    #[serde(default)]
    sender: Option<AgentNoticeSenderV1>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReleasedKind {
    ChildResults,
    RemoteMessage,
}

/// What this version stores for a child's results and a remote message
/// reads with the types of backends out today, waiting and in the timeline;
/// an account move's notice, stored with its summary, doesn't.
#[tokio::test]
async fn todays_two_kinds_are_stored_as_backends_out_today_read_them() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("released-notices.sqlite")).await;
    let released = |source: String| {
        let body: serde_json::Value = serde_json::from_str(&source).unwrap();
        serde_json::from_value::<ReleasedNotice>(body["notice"].clone())
    };
    let waiting = async |input: &str| -> String {
        sqlx::query_scalar(
            "SELECT record_json FROM remote_message_notices WHERE client_message_id = ?1",
        )
        .bind(input)
        .fetch_one(&store.pool)
        .await
        .unwrap()
    };

    take_remote_message(&store, "client-link-1", 1).await;
    released(stored_notice(&store, "client-link-1").await).unwrap();

    store
        .enqueue_agent_turn_from(&remote_input("child-results-1"), None, None)
        .await
        .unwrap();
    store
        .put_child_result_notices(&[super::child_result_notices::notice(
            "work-5",
            Some("child-results-1"),
        )])
        .await
        .unwrap();
    take(&store, "child-results-1", 2).await;
    released(stored_notice(&store, "child-results-1").await).unwrap();

    // An account move is a kind they don't know: whole, with its summary.
    let moved = AgentNoticeV1::account_move(AgentTurnFailureReasonV1::UsageLimit);
    store
        .enqueue_agent_turn_from(&remote_input("moved-1"), None, Some(&moved))
        .await
        .unwrap();
    let record: serde_json::Value = serde_json::from_str(&waiting("moved-1").await).unwrap();
    assert_eq!(record, serde_json::to_value(&moved).unwrap());
    assert!(serde_json::from_value::<ReleasedNotice>(record).is_err());
    take(&store, "moved-1", 3).await;
    assert!(released(stored_notice(&store, "moved-1").await).is_err());

    // A waiting remote message is its sender alone, as before.
    store
        .enqueue_agent_turn_from(
            &remote_input("client-link-2"),
            None,
            Some(&AgentNoticeV1::remote_message(from())),
        )
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_str::<AgentNoticeSenderV1>(&waiting("client-link-2").await).unwrap(),
        from()
    );
}
