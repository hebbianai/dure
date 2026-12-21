use dure_app::{
    AgentCancelQueuedTurnV1, AgentInputReceiptV1, AgentQueuedTurnStateV1, AgentQueuedTurnStore,
    AgentTimelineMessageRoleV1, CURRENT_STORE_SCHEMA_VERSION, ChildOutcomeV1, ChildResultNoticeV1,
    ChildResultPendingNoticeV1, OperationIdV1,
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
async fn a_refused_child_notice_drain_keeps_its_notice_in_the_fallback() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("child-notice-refused.sqlite")).await;
    let started = start_turn();
    store
        .record_agent_turn_intent(&started, None)
        .await
        .unwrap();
    let queued = queued_notice("child-results-refused", "The child finished.");
    store.enqueue_agent_turn(&queued, None).await.unwrap();
    store
        .put_child_result_notices(&[notice("work-5", Some("child-results-refused"))])
        .await
        .unwrap();
    let expected = tail(&store).await.queued_inputs.inputs[0]
        .notice
        .clone()
        .unwrap();
    let prepared = store
        .prepare_queued_agent_steer(&queued.interaction_session_id, &queued.runtime, 200)
        .await
        .unwrap()
        .unwrap();
    store
        .complete_agent_turn_effect(&dure_app::AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: queued.interaction_session_id.clone(),
            runtime: queued.runtime.clone(),
            client_message_id: queued.client_message_id.clone(),
            state: AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(json!({ "code": "turn_not_running" })),
            updated_at_ms: 201,
        })
        .await
        .unwrap();
    let page = tail(&store).await;
    assert_eq!(page.queued_inputs.inputs.len(), 1);
    let fallback = &page.queued_inputs.inputs[0];
    assert_eq!(
        fallback.client_message_id.as_str(),
        "child-results-refused-queued"
    );
    assert_eq!(fallback.notice.as_ref(), Some(&expected));
    assert_eq!(fallback.preview, prepared.intent.input);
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
    store.enqueue_agent_turn(&queued, None).await.unwrap();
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
    .for_read(7) else {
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

#[tokio::test]
async fn a_result_after_a_notice_was_drained_gets_its_own_later_input() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("notice-steer.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let first = queued_notice("child-results-1", "old queued text");
    store.enqueue_agent_turn(&first, None).await.unwrap();
    store
        .put_child_result_notices(&[notice("work-5", Some("child-results-1"))])
        .await
        .unwrap();
    let taken = store
        .prepare_queued_agent_steer(&first.interaction_session_id, &first.runtime, 200)
        .await
        .unwrap()
        .unwrap();
    assert!(taken.intent.input.contains("work-5"));
    assert!(!taken.intent.input.contains("old queued text"));

    let second = queued_notice("child-results-2", "another old text");
    store.enqueue_agent_turn(&second, None).await.unwrap();
    store
        .put_child_result_notices(&[notice("work-6", Some("child-results-2"))])
        .await
        .unwrap();
    let later = store
        .prepare_queued_agent_steer(&second.interaction_session_id, &second.runtime, 201)
        .await
        .unwrap()
        .unwrap();
    assert!(later.intent.input.contains("work-6"));
    assert!(!later.intent.input.contains("work-5"));
    assert_eq!(taken.intent.turn_id, later.intent.turn_id);
    let page = tail(&store).await;
    for (input, name) in [(&taken, "work-5"), (&later, "work-6")] {
        let row = page
            .rows
            .iter()
            .find(|row| {
                row.item.client_message_id.as_ref() == Some(&input.intent.client_message_id)
                    && row.item.body.is_turn_input()
            })
            .unwrap();
        let AgentTimelineItemBodyV1::Notice { notice, markdown } = &row.item.body else {
            panic!("the drained input must retain its notice");
        };
        assert_eq!(markdown, &input.intent.input);
        assert_eq!(notice.parts.len(), 1);
        assert_eq!(notice.parts[0].name, name);
    }
    for part in store
        .child_result_notices(&first.interaction_session_id)
        .await
        .unwrap()
    {
        assert!(part.pending.is_none());
        assert!(part.heard_part.is_some());
    }
    assert!(
        store
            .prepare_queued_agent_steer(&first.interaction_session_id, &first.runtime, 202)
            .await
            .unwrap()
            .is_none()
    );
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
    store.enqueue_agent_turn(&queued, None).await.unwrap();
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
    store.enqueue_agent_turn(&own, None).await.unwrap();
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

/// A notice is recorded taken, or withdrawn, as it read then: its receipts
/// say what a reader saw, not what it was queued with. Once withdrawn, it
/// takes no part.
#[tokio::test]
async fn a_notice_is_taken_and_withdrawn_as_it_read_then_and_takes_no_part_after() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("notice-receipts.sqlite")).await;
    let conversation = interaction_binding().interaction_session_id;
    let inspect = |id: &AgentClientMessageIdV1| {
        let (store, conversation, id) = (&store, &conversation, id.clone());
        async move {
            let Some(AgentInputReceiptV1::Queued { receipt }) =
                store.inspect_agent_input(conversation, &id).await.unwrap()
            else {
                panic!("queued input")
            };
            receipt
        }
    };

    // Withdrawn by a person after work-6 joined.
    let withdrawn = queued_notice(
        "child-results-1",
        "Your child Run **work-5** finished a turn.",
    );
    store.enqueue_agent_turn(&withdrawn, None).await.unwrap();
    store
        .put_child_result_notices(&[
            notice("work-5", Some("child-results-1")),
            notice("work-6", Some("child-results-1")),
        ])
        .await
        .unwrap();
    let shown = inspect(&withdrawn.client_message_id).await.intent.input;
    assert!(shown.starts_with("2 runs need a look: work-5, work-6 finished a turn\n"));
    let canceled = store
        .cancel_queued_agent_turn(
            &AgentCancelQueuedTurnV1 {
                schema_version: 1,
                interaction_session_id: conversation.clone(),
                client_message_id: withdrawn.client_message_id.clone(),
                notice_revision: None,
            },
            300,
        )
        .await
        .unwrap();
    assert_eq!(canceled.state, AgentQueuedTurnStateV1::Canceled);
    assert_eq!(canceled.intent.input, shown);
    assert_eq!(
        inspect(&withdrawn.client_message_id).await.intent.input,
        shown
    );
    assert!(matches!(
        store
            .replace_child_result_notices(&[(None, notice("work-7", Some("child-results-1")))])
            .await,
        Err(DomainStoreErrorV1::IdentityConflict { .. })
    ));

    // Taken by a turn after work-8 joined.
    let taken = queued_notice(
        "child-results-2",
        "Your child Run **work-7** finished a turn.",
    );
    store.enqueue_agent_turn(&taken, None).await.unwrap();
    store
        .put_child_result_notices(&[
            notice("work-7", Some("child-results-2")),
            notice("work-8", Some("child-results-2")),
        ])
        .await
        .unwrap();
    let started = store
        .prepare_queued_agent_turn(&conversation, &runtime(1), 400)
        .await
        .unwrap()
        .unwrap();
    let dispatched = inspect(&taken.client_message_id).await;
    assert_eq!(dispatched.state, AgentQueuedTurnStateV1::Dispatched);
    assert_eq!(dispatched.intent.input, started.intent.input);
    assert!(
        dispatched
            .intent
            .input
            .starts_with("2 runs need a look: work-7, work-8 finished a turn\n")
    );
}

/// A notice's preview is cut where a person's input of the same words is.
#[tokio::test]
async fn a_long_notice_previews_as_much_as_a_persons_input_of_the_same_words() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("notice-preview-cut.sqlite")).await;
    let words = format!("결과를 확인하세요 · {}", "작업이 끝났습니다. ".repeat(80));
    assert!(words.chars().count() > 512);
    let mut part = notice("work-5", Some("child-results-1"));
    part.pending.as_mut().unwrap().markdown = words.clone();
    store
        .enqueue_agent_turn(&queued_notice("child-results-1", "queued words"), None)
        .await
        .unwrap();
    store.put_child_result_notices(&[part]).await.unwrap();
    store
        .enqueue_agent_turn(&queued_notice("person-1", &words), None)
        .await
        .unwrap();
    let inputs = tail(&store).await.queued_inputs.inputs;
    assert!(inputs[0].notice.is_some());
    assert_eq!(inputs[0].preview, inputs[1].preview);
    assert_eq!(inputs[0].preview.chars().count(), 512);
    assert!(words.starts_with(&inputs[0].preview));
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
    store.enqueue_agent_turn(&queued, None).await.unwrap();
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
