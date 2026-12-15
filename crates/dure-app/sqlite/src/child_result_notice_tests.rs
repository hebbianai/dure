use dure_app::{
    AgentCancelQueuedTurnV1, AgentInputReceiptV1, AgentQueuedTurnStore, AgentTimelineMessageRoleV1,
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
            agent_id: Some(AgentIdV1::new(format!("agent-{run}")).unwrap()),
            name: run.into(),
            markdown: format!("Your child Run **{run}** finished a turn."),
        }),
        heard_part: None,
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
        store
            .child_result_notice(&first[1].operation_id)
            .await
            .unwrap(),
        Some(first[1].clone())
    );
    assert_eq!(
        store
            .child_result_notice(&OperationIdV1::new("work-9").unwrap())
            .await
            .unwrap(),
        None
    );

    let mut heard = notice("work-5", None);
    heard.heard = Some("turn_completed:work-5:1".into());
    let replaced = [heard, notice("work-6", Some("notice-2"))];
    store.put_child_result_notices(&replaced).await.unwrap();
    assert_eq!(
        store.child_result_notices(&conversation).await.unwrap(),
        replaced
    );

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

fn queued_notice(id: &str, text: &str) -> AgentStartTurnIntentV1 {
    AgentStartTurnIntentV1 {
        turn_id: AgentTurnIdV1::new(id).unwrap(),
        client_message_id: AgentClientMessageIdV1::new(id).unwrap(),
        input: text.into(),
        ..start_turn()
    }
}

#[tokio::test]
async fn a_queued_notice_says_what_waits_in_it_when_a_turn_takes_it_and_hears_it_then() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("notice-dispatch.sqlite")).await;
    let conversation = interaction_binding().interaction_session_id;
    // The queued text is older than what waits now: work-6 joined since.
    let queued = queued_notice(
        "child-results-1",
        "Your child Run **work-5** finished a turn.",
    );
    store.enqueue_agent_turn(&queued).await.unwrap();
    store
        .put_child_result_notices(&[
            notice("work-5", Some("child-results-1")),
            notice("work-6", Some("child-results-1")),
        ])
        .await
        .unwrap();

    let page = tail(&store).await;
    let waiting = page.queued_inputs.inputs[0].notice.clone().unwrap();
    assert_eq!(
        waiting
            .parts
            .iter()
            .map(|part| part.name.as_str())
            .collect::<Vec<_>>(),
        ["work-5", "work-6"]
    );

    let started = store
        .prepare_queued_agent_turn(&conversation, &runtime(1), 200)
        .await
        .unwrap()
        .unwrap();
    assert!(
        started
            .intent
            .input
            .starts_with("2 runs need a look: work-5, work-6 finished a turn\n")
    );
    let row = tail(&store)
        .await
        .rows
        .into_iter()
        .find(|row| {
            row.item.client_message_id == Some(queued.client_message_id.clone())
                && row.item.body.is_turn_input()
        })
        .unwrap();
    let AgentTimelineItemBodyV1::Notice {
        notice: shown,
        markdown,
    } = &row.item.body
    else {
        panic!("{:?}", row.item.body)
    };
    assert_eq!(shown, &waiting);
    assert_eq!(markdown, &started.intent.input);
    // What the turn took is heard in the same transaction, with the notice
    // that gave it.
    for part in store.child_result_notices(&conversation).await.unwrap() {
        assert_eq!(part.pending, None);
        assert_eq!(
            part.heard.as_deref(),
            Some(format!("turn_completed:{}:1", part.operation_id).as_str())
        );
        assert_eq!(part.heard_part.unwrap().input_id, queued.client_message_id);
    }
    // A v7 reader sees the user message it saw before notices were typed.
    let AgentTimelineReadV1::Page { page } = AgentTimelineReadV1::Page {
        page: Box::new(tail(&store).await),
    }
    .into_v7() else {
        panic!("page")
    };
    assert!(
        page.rows
            .iter()
            .all(|row| !matches!(row.item.body, AgentTimelineItemBodyV1::Notice { .. }))
    );
    assert!(page.rows.iter().any(|row| row.item.body
        == AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::User,
            markdown: started.intent.input.clone(),
        }));
}

/// What a queued notice says is read from its children's records, so its
/// readers see each change without the queue being rewritten. Once it left
/// the queue, no part is recorded as waiting in it.
#[tokio::test]
async fn a_queued_notice_reads_as_its_records_say_and_takes_no_part_once_it_left_the_queue() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("notice-preview.sqlite")).await;
    let conversation = interaction_binding().interaction_session_id;
    let queued = queued_notice(
        "child-results-1",
        "Your child Run **work-5** finished a turn.",
    );
    store.enqueue_agent_turn(&queued).await.unwrap();
    let first = notice("work-5", Some("child-results-1"));
    store
        .replace_child_result_notices(&[(None, first.clone())])
        .await
        .unwrap();
    // work-6 joins; the queued text is not touched.
    let joined = notice("work-6", Some("child-results-1"));
    store
        .replace_child_result_notices(&[(None, joined.clone())])
        .await
        .unwrap();
    let preview = tail(&store).await.queued_inputs.inputs[0].preview.clone();
    assert!(
        preview.starts_with("2 runs need a look: work-5, work-6 finished a turn\n"),
        "{preview}"
    );
    let Some(AgentInputReceiptV1::Queued { receipt }) = store
        .inspect_agent_input(&conversation, &queued.client_message_id)
        .await
        .unwrap()
    else {
        panic!("queued")
    };
    assert!(receipt.intent.input.starts_with(&preview));
    // A person's own queued input reads as they wrote it.
    let own = queued_notice("person-1", "Also mention the new keyboard shortcut.");
    store.enqueue_agent_turn(&own).await.unwrap();
    assert_eq!(
        tail(&store).await.queued_inputs.inputs[1].preview,
        "Also mention the new keyboard shortcut."
    );

    // A turn takes it; a part recorded for it after that is refused.
    store
        .prepare_queued_agent_turn(&conversation, &runtime(1), 200)
        .await
        .unwrap()
        .unwrap();
    let late = notice("work-7", Some("child-results-1"));
    assert!(matches!(
        store
            .replace_child_result_notices(&[(None, late.clone())])
            .await,
        Err(DomainStoreErrorV1::IdentityConflict { .. })
    ));
    assert_eq!(
        store.child_result_notice(&late.operation_id).await.unwrap(),
        None
    );
    // A part in a steer, which was never queued, is recorded.
    store
        .replace_child_result_notices(&[(None, notice("work-7", Some("child-results-2")))])
        .await
        .unwrap();
}

#[tokio::test]
async fn a_person_withdraws_only_the_notice_revision_they_saw_and_hears_it() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("notice-withdraw.sqlite")).await;
    let conversation = interaction_binding().interaction_session_id;
    let queued = queued_notice(
        "child-results-1",
        "Your child Run **work-5** finished a turn.",
    );
    store.enqueue_agent_turn(&queued).await.unwrap();
    store
        .put_child_result_notices(&[notice("work-5", Some("child-results-1"))])
        .await
        .unwrap();
    let seen = tail(&store).await.queued_inputs.inputs[0]
        .notice
        .clone()
        .unwrap()
        .revision;
    // work-6 joins after the person's view.
    store
        .put_child_result_notices(&[notice("work-6", Some("child-results-1"))])
        .await
        .unwrap();
    let withdraw = |revision: &str| AgentCancelQueuedTurnV1 {
        schema_version: 1,
        interaction_session_id: conversation.clone(),
        client_message_id: queued.client_message_id.clone(),
        notice_revision: Some(revision.into()),
    };
    assert!(matches!(
        store.cancel_queued_agent_turn(&withdraw(&seen), 300).await,
        Err(DomainStoreErrorV1::IdentityConflict { .. })
    ));
    assert_eq!(tail(&store).await.queued_inputs.inputs.len(), 1);
    let current = tail(&store).await.queued_inputs.inputs[0]
        .notice
        .clone()
        .unwrap()
        .revision;
    store
        .cancel_queued_agent_turn(&withdraw(&current), 300)
        .await
        .unwrap();
    assert!(tail(&store).await.queued_inputs.inputs.is_empty());
    for part in store.child_result_notices(&conversation).await.unwrap() {
        assert_eq!(part.pending, None);
        assert!(part.heard.is_some());
    }
}
