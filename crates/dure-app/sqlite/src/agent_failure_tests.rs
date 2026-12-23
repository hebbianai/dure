use super::*;
use dure_app::{AgentTimelineMessageRoleV1, AgentTurnFailureReasonV1};

pub(super) fn failure_row(sequence: i64, detail: Option<&str>) -> AgentTimelineMutationV1 {
    AgentTimelineMutationV1::Append {
        item: AgentTimelineItemDraftV1 {
            item_id: AgentTimelineItemIdV1::new(format!("failure-{sequence}")).unwrap(),
            turn_id: Some(start_turn().turn_id),
            client_message_id: Some(start_turn().client_message_id),
            provider_message_id: None,
            body: AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::TurnFailed,
                detail: detail.map(str::to_string),
            },
            created_at_ms: 200 + sequence,
        },
    }
}

#[tokio::test]
async fn long_failed_input_survives_pagination_and_store_reopen() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("failed-input.sqlite");
    let store = provision(&path).await;
    let intent = start_turn();
    store.record_agent_turn_intent(&intent, None).await.unwrap();
    for sequence in 1..=130 {
        store
            .apply_agent_provider_event(&provider_event(
                sequence,
                vec![AgentTimelineMutationV1::Append {
                    item: AgentTimelineItemDraftV1 {
                        item_id: AgentTimelineItemIdV1::new(format!("progress-{sequence}"))
                            .unwrap(),
                        turn_id: Some(intent.turn_id.clone()),
                        client_message_id: Some(intent.client_message_id.clone()),
                        provider_message_id: None,
                        body: AgentTimelineItemBodyV1::Message {
                            role: AgentTimelineMessageRoleV1::Assistant,
                            markdown: format!("Progress {sequence}"),
                        },
                        created_at_ms: 200 + sequence,
                    },
                }],
            ))
            .await
            .unwrap();
    }
    store
        .apply_agent_provider_event(&provider_event(
            131,
            vec![failure_row(131, Some("usage_limit"))],
        ))
        .await
        .unwrap();
    let expected = dure_app::AgentTimelineFailureV1 {
        item_id: AgentTimelineItemIdV1::new("failure-131").unwrap(),
        created_at_ms: 331,
        reason: AgentTurnFailureReasonV1::UsageLimit,
        user_input: Some(intent.input),
    };
    let recent = read_page(&store, AgentTimelineReadDirectionV1::Tail, None, 1).await;
    assert_eq!(recent.rows.len(), 1);
    assert!(recent.has_more);
    assert_eq!(recent.latest_failure, Some(expected.clone()));
    let historical = read_page(
        &store,
        AgentTimelineReadDirectionV1::Before,
        Some(recent.final_cursor),
        1,
    )
    .await;
    assert_eq!(historical.latest_failure, Some(expected.clone()));
    let first = read_page(
        &store,
        AgentTimelineReadDirectionV1::After,
        Some(AgentTimelineCursorV1 {
            epoch: interaction_binding().timeline_epoch,
            sequence: 0,
        }),
        1,
    )
    .await;
    assert!(first.has_more);
    assert_eq!(first.latest_failure, Some(expected.clone()));
    drop(store);
    let reopened = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(tail(&reopened).await.latest_failure, Some(expected));
}

#[tokio::test]
async fn current_turn_boundaries_replace_failure_even_on_historical_pages() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("current-boundary.sqlite");
    let store = provision(&path).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![failure_row(1, Some("usage_limit"))],
        ))
        .await
        .unwrap();
    let failed = tail(&store).await;
    assert!(failed.latest_failure.is_some());
    for (offset, state) in [
        AgentTimelineLifecycleStateV1::TurnStarted,
        AgentTimelineLifecycleStateV1::TurnCompleted,
        AgentTimelineLifecycleStateV1::TurnCanceled,
    ]
    .into_iter()
    .enumerate()
    {
        let sequence = 2 + offset as i64;
        store
            .apply_agent_provider_event(&provider_event(
                sequence,
                vec![session_lifecycle(
                    &format!("new-boundary-{sequence}"),
                    state,
                    300 + sequence,
                )],
            ))
            .await
            .unwrap();
        let old = read_page(
            &store,
            AgentTimelineReadDirectionV1::Before,
            Some(failed.final_cursor.clone()),
            1,
        )
        .await;
        assert_eq!(old.latest_failure, None);
    }
    store
        .apply_agent_provider_event(&provider_event(5, vec![failure_row(5, Some("rate_limit"))]))
        .await
        .unwrap();
    assert!(tail(&store).await.latest_failure.is_some());
    let mut redirected = start_turn();
    redirected.turn_id = AgentTurnIdV1::new("human-turn").unwrap();
    redirected.client_message_id = AgentClientMessageIdV1::new("human-input").unwrap();
    redirected.input = "A new direction".into();
    store
        .record_agent_turn_intent(&redirected, None)
        .await
        .unwrap();
    assert_eq!(tail(&store).await.latest_failure, None);
    drop(store);
    let reopened = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(tail(&reopened).await.latest_failure, None);
}

#[tokio::test]
async fn unknown_failures_and_unrelated_input_never_resurrect_old_recovery() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("failure-identity.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![failure_row(1, Some("usage_limit"))],
        ))
        .await
        .unwrap();
    for (index, detail) in [None, Some("unclassified provider prose")]
        .into_iter()
        .enumerate()
    {
        let sequence = index as i64 + 2;
        store
            .apply_agent_provider_event(&provider_event(
                sequence,
                vec![failure_row(sequence, detail)],
            ))
            .await
            .unwrap();
        assert_eq!(tail(&store).await.latest_failure, None);
    }
    let AgentTimelineMutationV1::Append { mut item } =
        failure_row(4, Some("authentication_failed"))
    else {
        unreachable!()
    };
    item.turn_id = Some(AgentTurnIdV1::new("imported-turn").unwrap());
    item.client_message_id = None;
    store
        .apply_agent_provider_event(&provider_event(
            4,
            vec![AgentTimelineMutationV1::Append { item }],
        ))
        .await
        .unwrap();
    let projected = tail(&store).await.latest_failure.unwrap();
    assert_eq!(
        projected.reason,
        AgentTurnFailureReasonV1::AuthenticationFailed
    );
    assert_eq!(projected.user_input, None);
    store
        .apply_agent_provider_event(&provider_event(
            5,
            vec![session_lifecycle(
                "ready-after-failure",
                AgentTimelineLifecycleStateV1::SessionReady,
                400,
            )],
        ))
        .await
        .unwrap();
    assert_eq!(tail(&store).await.latest_failure, Some(projected));
}

/// A provider session start as the Claude bridge writes it: not again while
/// the conversation already reads as running.
fn start_session(item_id: &str, created_at_ms: i64) -> AgentTimelineMutationV1 {
    let AgentTimelineMutationV1::Append { item } = session_lifecycle(
        item_id,
        AgentTimelineLifecycleStateV1::SessionReady,
        created_at_ms,
    ) else {
        unreachable!()
    };
    AgentTimelineMutationV1::StartSession { item }
}

/// A launch starts its session once (#2084). A start the timeline already
/// holds is that launch's replay: it adds nothing, even after a row another
/// launch's start would follow, and whatever time it carries, which a launch
/// that stamps its start when it is up gives each replay anew.
#[tokio::test]
async fn a_replayed_session_start_adds_nothing() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("replayed-start.sqlite")).await;
    store
        .apply_agent_provider_event(&provider_event(1, vec![start_session("ready-1", 120)]))
        .await
        .unwrap();
    store
        .apply_agent_provider_event(&provider_event(
            2,
            vec![session_lifecycle(
                "provider-exited",
                AgentTimelineLifecycleStateV1::SessionExited,
                150,
            )],
        ))
        .await
        .unwrap();
    let exited = tail(&store).await;

    let replayed = store
        .apply_agent_provider_event(&provider_event(3, vec![start_session("ready-1", 160)]))
        .await
        .unwrap();

    assert!(!replayed.timeline_changed);
    let page = tail(&store).await;
    assert_eq!(
        page.rows, exited.rows,
        "the launch's exit stays its newest row"
    );
}

/// A turn its runtime's replacement closed holds the conversation in error
/// only until the replacement's session is ready (#1992), whether the provider
/// it replaced recorded its exit or ended without a word (a killed Host). Either
/// way the replacement's start is written as a row, so readers are told. A
/// later replacement does not bring the failure back. The turn's input and the
/// row that says why it failed stay in the conversation. Every other failure
/// outlasts a ready session, as above.
#[tokio::test]
async fn a_turn_its_runtime_replacement_closed_clears_once_the_replacement_is_ready() {
    for exit_recorded in [true, false] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("replaced-turn.sqlite")).await;
        store
            .apply_agent_provider_event(&provider_event(1, vec![start_session("ready-1", 120)]))
            .await
            .unwrap();
        let intent = start_turn();
        store.record_agent_turn_intent(&intent, None).await.unwrap();
        if exit_recorded {
            store
                .apply_agent_provider_event(&provider_event(
                    2,
                    vec![session_lifecycle(
                        "provider-exited",
                        AgentTimelineLifecycleStateV1::SessionExited,
                        150,
                    )],
                ))
                .await
                .unwrap();
        }
        let replacement =
            |source: u32, target: u32, revision: i64, at_ms: i64| AgentRuntimeReplacementV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: interaction_binding().interaction_session_id,
                expected_binding_revision: revision,
                source: runtime(source),
                source_execution_profile: interaction_binding().execution_profile,
                target: runtime(target),
                target_execution_profile: interaction_binding().execution_profile,
                provider_conversation_ref: Some("conversation-1".into()),
                replaced_at_ms: at_ms,
                target_provider_id: None,
            };
        store
            .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
            .await
            .unwrap();

        // Until the replacement is up, the closed turn is the latest failure.
        let failure = tail(&store)
            .await
            .latest_failure
            .expect("the closed turn is the latest failure");
        assert_eq!(failure.reason, AgentTurnFailureReasonV1::RuntimeReplaced);
        assert_eq!(failure.user_input.as_deref(), Some(intent.input.as_str()));

        let on = |generation, sequence, mutations| {
            let mut event = provider_event(sequence, mutations);
            event.event.runtime = runtime(generation);
            event
        };
        let started = store
            .apply_agent_provider_event(&on(2, 1, vec![start_session("ready-2", 170)]))
            .await
            .unwrap();
        assert!(started.timeline_changed, "exit recorded: {exit_recorded}");
        let resumed = tail(&store).await;
        assert_eq!(
            resumed.latest_failure, None,
            "exit recorded: {exit_recorded}"
        );
        assert!(resumed.active_turn.is_none());
        let failed = resumed
            .rows
            .iter()
            .find(|row| row.item.item_id == failure.item_id)
            .expect("the failed turn's row stays");
        assert_eq!(
            failed.item.body,
            AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::TurnFailed,
                detail: Some("runtime_replaced".into()),
            }
        );
        assert!(resumed.rows.iter().any(|row| matches!(
            &row.item.body,
            AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::User,
                markdown,
            } if *markdown == intent.input
        )));
        // The running session's start is not written twice.
        let restarted = store
            .apply_agent_provider_event(&on(2, 2, vec![start_session("ready-2-init", 175)]))
            .await
            .unwrap();
        assert!(!restarted.timeline_changed);

        // Another replacement with no turn open closes nothing, and the
        // failure stays cleared before and after it comes up.
        store
            .replace_agent_interaction_runtime(&replacement(2, 3, 2, 180))
            .await
            .unwrap();
        assert_eq!(tail(&store).await.latest_failure, None);
        store
            .apply_agent_provider_event(&on(3, 1, vec![start_session("ready-3", 190)]))
            .await
            .unwrap();
        assert_eq!(tail(&store).await.latest_failure, None);
        assert_eq!(tail(&store).await.rows.len(), resumed.rows.len());
    }
}

#[tokio::test]
async fn clean_session_exit_clears_runtime_replaced_but_preserves_provider_errors() {
    // Legacy replacement sessions exited cleanly with code 0 without emitting
    // `session_ready`; `runtime_replaced` must not stay stuck in error forever.
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("clean-exit-replaced.sqlite")).await;
    store
        .apply_agent_provider_event(&provider_event(1, vec![start_session("ready-1", 100)]))
        .await
        .unwrap();
    let intent = start_turn();
    store.record_agent_turn_intent(&intent, None).await.unwrap();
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
            replaced_at_ms: 120,
            target_provider_id: None,
        })
        .await
        .unwrap();
    assert_eq!(
        tail(&store).await.latest_failure.unwrap().reason,
        AgentTurnFailureReasonV1::RuntimeReplaced
    );

    let exit_row = |id: &str, detail: &str, at_ms: i64| AgentTimelineMutationV1::Append {
        item: AgentTimelineItemDraftV1 {
            item_id: AgentTimelineItemIdV1::new(id).unwrap(),
            turn_id: None,
            client_message_id: None,
            provider_message_id: None,
            body: AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::SessionExited,
                detail: Some(detail.to_string()),
            },
            created_at_ms: at_ms,
        },
    };
    let on = |generation, sequence, mutations| {
        let mut event = provider_event(sequence, mutations);
        event.event.runtime = runtime(generation);
        event
    };

    // Non-zero exit keeps the replacement failure visible.
    store
        .apply_agent_provider_event(&on(
            2,
            1,
            vec![exit_row("exit-crash", r#"{"code":1,"signal":null}"#, 130)],
        ))
        .await
        .unwrap();
    assert_eq!(
        tail(&store).await.latest_failure.unwrap().reason,
        AgentTurnFailureReasonV1::RuntimeReplaced
    );

    // Clean exit (code 0, no signal) clears `runtime_replaced`.
    store
        .apply_agent_provider_event(&on(
            2,
            2,
            vec![exit_row("exit-clean", r#"{"code":0,"signal":null}"#, 140)],
        ))
        .await
        .unwrap();
    assert_eq!(tail(&store).await.latest_failure, None);

    // A genuine provider_error is NOT cleared by a subsequent clean exit.
    let mut second = start_turn();
    second.client_message_id = AgentClientMessageIdV1::new("client-2").unwrap();
    second.turn_id = AgentTurnIdV1::new("turn-2").unwrap();
    second.runtime = runtime(2);
    store.record_agent_turn_intent(&second, None).await.unwrap();
    store
        .apply_agent_provider_event(&on(
            2,
            3,
            vec![
                AgentTimelineMutationV1::Append {
                    item: AgentTimelineItemDraftV1 {
                        item_id: AgentTimelineItemIdV1::new("fail-2").unwrap(),
                        turn_id: Some(second.turn_id.clone()),
                        client_message_id: Some(second.client_message_id.clone()),
                        provider_message_id: None,
                        body: AgentTimelineItemBodyV1::Lifecycle {
                            state: AgentTimelineLifecycleStateV1::TurnFailed,
                            detail: Some("provider_error".to_string()),
                        },
                        created_at_ms: 160,
                    },
                },
                exit_row("exit-clean-2", r#"{"code":0,"signal":null}"#, 170),
            ],
        ))
        .await
        .unwrap();
    assert_eq!(
        tail(&store).await.latest_failure.unwrap().reason,
        AgentTurnFailureReasonV1::ProviderError
    );
}
