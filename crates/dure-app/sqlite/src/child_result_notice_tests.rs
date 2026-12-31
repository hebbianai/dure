use dure_app::{
    AgentCancelQueuedTurnV1, AgentInputReceiptV1, AgentQueuedTurnStateV1, AgentQueuedTurnStore,
    AgentTimelineMessageRoleV1, CURRENT_STORE_SCHEMA_VERSION, ChildOutcomeV1, ChildResultNoticeV1,
    ChildResultPendingNoticeV1, OperationIdV1,
};

use super::*;

#[path = "child_result_refused_tests.rs"]
mod refused;

pub(super) fn notice(run: &str, pending: Option<&str>) -> ChildResultNoticeV1 {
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

/// A page rebuilt from Claude's transcript restores Dure's delivered child-results
/// notice as a `Notice` row by matching Dure's own recorded provider_message_id ->
/// client_message_id -> Notice lineage, while a person's message with the exact
/// same text (or a transcript whose notice record is gone) stays a User message (#2236).
#[tokio::test]
async fn rebuilt_history_restores_recorded_child_notice_without_matching_text() {
    let root = TempDir::new().unwrap();
    let first_binding = AgentInteractionBindingV1 {
        provider_id: ProviderIdV1::new("claude").unwrap(),
        provider_conversation_ref: Some("claude-conv-2236".into()),
        history_complete: true,
        ..interaction_binding()
    };
    let store = provision_with_binding(
        &root.path().join("rebuilt-notice.sqlite"),
        first_binding.clone(),
    )
    .await;

    // Deliver a child-results notice on session 1.
    let queued = queued_notice("child-results-1", "queued words");
    store.enqueue_agent_turn(&queued, None).await.unwrap();
    store
        .put_child_result_notices(&[notice("work-5", Some("child-results-1"))])
        .await
        .unwrap();
    let taken = store
        .prepare_queued_agent_turn(
            &first_binding.interaction_session_id,
            &first_binding.runtime,
            200,
        )
        .await
        .unwrap()
        .unwrap();
    let notice_markdown = taken.intent.input.clone();
    let notice_id = taken.intent.client_message_id.clone();

    // Record Claude's provider_user_message evidence linking client_message_id -> provider_message_id.
    store
        .apply_agent_provider_event(&AgentProviderEventCommitV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: first_binding.interaction_session_id.clone(),
            event: AgentProviderEventIdentityV1 {
                runtime: first_binding.runtime.clone(),
                sequence: 1,
            },
            source_fingerprint: "provider-user-message-1".into(),
            mutations: vec![AgentTimelineMutationV1::Append {
                item: AgentTimelineItemDraftV1 {
                    item_id: AgentTimelineItemIdV1::new("evidence-notice-uuid").unwrap(),
                    turn_id: None,
                    client_message_id: Some(notice_id),
                    provider_message_id: Some(
                        AgentProviderMessageIdV1::new("claude-uuid-notice").unwrap(),
                    ),
                    body: AgentTimelineItemBodyV1::ProviderEvidence {
                        namespace: "provider.claude".into(),
                        kind: "provider_user_message".into(),
                        value: serde_json::json!({ "providerMessageId": "claude-uuid-notice" }),
                    },
                    created_at_ms: 210,
                },
            }],
            recorded_at_ms: 210,
        })
        .await
        .unwrap();

    // A second agent resumes the same Claude conversation and rebuilds its timeline
    // from Claude's transcript. The transcript carries both the delivered notice and
    // a person's own message with the exact same text.
    let second_agent = AgentIdV1::new("agent-2236-resumed").unwrap();
    store
        .upsert_agent(&AgentRecordV1 {
            agent_id: second_agent.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: ProviderIdV1::new("claude").unwrap(),
            display_name: "resumed".into(),
            created_at_ms: 300,
            updated_at_ms: 300,
        })
        .await
        .unwrap();
    let resumed_binding = AgentInteractionBindingV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: AgentInteractionSessionIdV1::new("interaction-2236-resumed")
            .unwrap(),
        agent_id: second_agent,
        provider_id: ProviderIdV1::new("claude").unwrap(),
        execution_profile: first_binding.execution_profile.clone(),
        provider_conversation_ref: Some("claude-conv-2236".into()),
        runtime: AgentProviderRuntimeFenceV1 {
            runtime_generation: "runtime-gen-2".into(),
            provider_epoch: "epoch-2".into(),
        },
        timeline_epoch: AgentTimelineEpochV1::new("timeline-2").unwrap(),
        history_complete: false,
        binding_revision: 1,
        created_at_ms: 300,
        updated_at_ms: 300,
    };
    store
        .create_agent_interaction(&resumed_binding)
        .await
        .unwrap();

    let snapshot = AgentHistorySnapshotV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        binding: resumed_binding.clone(),
        items: vec![
            AgentTimelineItemDraftV1 {
                item_id: AgentTimelineItemIdV1::new("rebuilt-notice").unwrap(),
                turn_id: None,
                client_message_id: None,
                provider_message_id: Some(
                    AgentProviderMessageIdV1::new("claude-uuid-notice").unwrap(),
                ),
                body: AgentTimelineItemBodyV1::Message {
                    role: AgentTimelineMessageRoleV1::User,
                    markdown: notice_markdown.clone(),
                },
                created_at_ms: 210,
            },
            AgentTimelineItemDraftV1 {
                item_id: AgentTimelineItemIdV1::new("rebuilt-person-same-text").unwrap(),
                turn_id: None,
                client_message_id: None,
                provider_message_id: Some(
                    AgentProviderMessageIdV1::new("claude-uuid-person").unwrap(),
                ),
                body: AgentTimelineItemBodyV1::Message {
                    role: AgentTimelineMessageRoleV1::User,
                    markdown: notice_markdown.clone(),
                },
                created_at_ms: 250,
            },
        ],
        observed_at_ms: 310,
        held_history_end: None,
    };
    store.reconcile_agent_history(&snapshot).await.unwrap();

    let read_tail = |session: AgentInteractionSessionIdV1| {
        let store = store.clone();
        async move {
            let AgentTimelineReadV1::Page { page } = store
                .read_agent_timeline(&AgentTimelineReadRequestV1 {
                    schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                    interaction_session_id: session,
                    direction: AgentTimelineReadDirectionV1::Tail,
                    cursor: None,
                    limit: 20,
                })
                .await
                .unwrap()
            else {
                panic!("expected timeline page");
            };
            page
        }
    };

    let rebuilt_page = read_tail(resumed_binding.interaction_session_id.clone()).await;
    assert_eq!(rebuilt_page.rows.len(), 2);
    match &rebuilt_page.rows[0].item.body {
        AgentTimelineItemBodyV1::Notice { notice, markdown } => {
            assert_eq!(notice.kind, dure_app::AgentNoticeKindV1::ChildResults);
            assert_eq!(markdown, &notice_markdown);
        }
        other => panic!("expected Notice row for delivered child notice, got {other:?}"),
    }
    match &rebuilt_page.rows[1].item.body {
        AgentTimelineItemBodyV1::Message { role, markdown } => {
            assert_eq!(role, &AgentTimelineMessageRoleV1::User);
            assert_eq!(markdown, &notice_markdown);
        }
        other => panic!("expected User message for person's identical text, got {other:?}"),
    }

    // A conversation with no recorded notice leaves even identical text as a plain User message.
    let unrecorded_agent = AgentIdV1::new("agent-2236-other").unwrap();
    store
        .upsert_agent(&AgentRecordV1 {
            agent_id: unrecorded_agent.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: ProviderIdV1::new("claude").unwrap(),
            display_name: "other".into(),
            created_at_ms: 400,
            updated_at_ms: 400,
        })
        .await
        .unwrap();
    let other_binding = AgentInteractionBindingV1 {
        interaction_session_id: AgentInteractionSessionIdV1::new("interaction-2236-other").unwrap(),
        agent_id: unrecorded_agent,
        provider_conversation_ref: Some("claude-conv-other".into()),
        timeline_epoch: AgentTimelineEpochV1::new("timeline-3").unwrap(),
        ..resumed_binding
    };
    store
        .create_agent_interaction(&other_binding)
        .await
        .unwrap();
    store
        .reconcile_agent_history(&AgentHistorySnapshotV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            binding: other_binding.clone(),
            items: vec![AgentTimelineItemDraftV1 {
                item_id: AgentTimelineItemIdV1::new("rebuilt-unrecorded").unwrap(),
                turn_id: None,
                client_message_id: None,
                provider_message_id: Some(
                    AgentProviderMessageIdV1::new("claude-uuid-notice").unwrap(),
                ),
                body: AgentTimelineItemBodyV1::Message {
                    role: AgentTimelineMessageRoleV1::User,
                    markdown: notice_markdown,
                },
                created_at_ms: 410,
            }],
            observed_at_ms: 420,
            held_history_end: None,
        })
        .await
        .unwrap();
    let other_page = read_tail(other_binding.interaction_session_id).await;
    assert!(matches!(
        &other_page.rows[0].item.body,
        AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::User,
            ..
        }
    ));
}

pub(super) async fn spawn_worker(store: &SqliteDomainStore, run: &str, session_only: bool) {
    use crate::agent_spawn_tests::{planned, spawn_draft};
    use dure_app::{
        AgentSpawnJournalStore, AgentSpawnWorktreePolicyV1, create_agent_spawn_plan_v1,
    };
    let mut draft = spawn_draft(
        run,
        run,
        false,
        &format!("agent-{run}"),
        AgentSpawnWorktreePolicyV1::ProjectRoot,
    );
    if session_only {
        draft.request.parent = Some(dure_app::AgentSpawnParentV1 {
            session_id: "old-session".into(),
            workspace_id: "old-workspace".into(),
        });
    } else {
        draft.request.parent_agent = Some(dure_app::AgentSpawnParentAgentV1 {
            agent_id: interaction_binding().agent_id,
        });
    }
    let plan = create_agent_spawn_plan_v1(draft).unwrap();
    store
        .append_agent_spawn_event(&planned(&plan))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_session_without_a_single_lead_keeps_its_chat_notice() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("session-only.sqlite")).await;
    spawn_worker(&store, "work-5", true).await;
    let mut part = notice("work-5", Some("accepted"));
    part.hear_pending();
    store
        .put_child_result_notices(std::slice::from_ref(&part))
        .await
        .unwrap();
    let waiting = store
        .unhear_child_result_notices(
            &part.interaction_session_id,
            &[AgentClientMessageIdV1::new("accepted").unwrap()],
        )
        .await
        .unwrap();
    assert_eq!(waiting.len(), 1);
    assert!(waiting[0].pending.is_some());
    assert!(store.waiting_child_results().await.unwrap().is_empty());
}
