use dure_app::{
    CURRENT_STORE_SCHEMA_VERSION, ChildOutcomeV1, ChildResultNoticeV1, ChildResultPendingNoticeV1,
    OperationIdV1,
};

use super::*;

fn notice(run: &str, pending: Option<&str>) -> ChildResultNoticeV1 {
    ChildResultNoticeV1 {
        schema_version: 1,
        operation_id: OperationIdV1::new(run).unwrap(),
        interaction_session_id: interaction_binding().interaction_session_id,
        heard: None,
        heard_turn: None,
        pending: pending.map(|input| ChildResultPendingNoticeV1 {
            marker: format!("turn_completed:{run}:1"),
            outcome: ChildOutcomeV1::TurnCompleted,
            input_id: AgentClientMessageIdV1::new(input).unwrap(),
            name: run.into(),
            markdown: format!("Your child Run **{run}** finished a turn."),
        }),
        updated_at_ms: 1,
    }
}

#[tokio::test]
async fn the_parts_of_one_notice_are_replaced_together() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("notices.sqlite")).await;
    let conversation = interaction_binding().interaction_session_id;
    assert!(
        store
            .child_result_notices(&conversation)
            .await
            .unwrap()
            .is_empty()
    );

    let first = [
        notice("work-5", Some("notice-1")),
        notice("work-6", Some("notice-1")),
    ];
    store.put_child_result_notices(&first).await.unwrap();
    assert_eq!(
        store.child_result_notices(&conversation).await.unwrap(),
        first
    );
    assert_eq!(
        store.child_result_notice_conversations().await.unwrap(),
        std::slice::from_ref(&conversation)
    );

    let mut heard = notice("work-5", None);
    heard.heard = Some("turn_completed:work-5:1".into());
    let replaced = [heard, notice("work-6", Some("notice-2"))];
    store.put_child_result_notices(&replaced).await.unwrap();
    assert_eq!(
        store.child_result_notices(&conversation).await.unwrap(),
        replaced
    );

    // Nothing waits once every part is heard.
    let mut quiet = replaced.clone();
    quiet[1].hear_pending();
    store.put_child_result_notices(&quiet).await.unwrap();
    assert!(
        store
            .child_result_notice_conversations()
            .await
            .unwrap()
            .is_empty()
    );
    store.put_child_result_notices(&replaced).await.unwrap();

    // An invalid part refuses the whole write.
    let mut invalid = notice("work-7", Some("notice-3"));
    invalid.schema_version = 2;
    assert!(
        store
            .put_child_result_notices(&[notice("work-5", None), invalid])
            .await
            .is_err()
    );
    assert_eq!(
        store.child_result_notices(&conversation).await.unwrap(),
        replaced
    );
}

#[tokio::test]
async fn schema_seventy_three_gains_the_notice_table() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("notices.sqlite");
    let store = provision(&path).await;
    sqlx::query("DROP TABLE child_result_notices")
        .execute(&store.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE store_metadata SET schema_version = 73")
        .execute(&store.pool)
        .await
        .unwrap();
    store.close().await;

    let migrated = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        migrated.schema_info().schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    let part = notice("work-5", Some("notice-1"));
    migrated
        .put_child_result_notices(std::slice::from_ref(&part))
        .await
        .unwrap();
    assert_eq!(
        migrated
            .child_result_notices(&interaction_binding().interaction_session_id)
            .await
            .unwrap(),
        [part]
    );
}
