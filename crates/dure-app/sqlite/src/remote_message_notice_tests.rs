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
