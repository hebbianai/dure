use dure_app::{
    AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentClientMessageIdV1, AgentCompletePendingAnswerV1,
    AgentExecutionProfileV1, AgentHistoryHydrationDispositionV1, AgentHistorySnapshotV1, AgentIdV1,
    AgentInteractionBindingV1, AgentInteractionRequestIdV1, AgentInteractionSessionIdV1,
    AgentPendingAnswerIntentV1, AgentPendingAnswerStateV1, AgentPendingRequestDraftV1,
    AgentPendingRequestKindV1, AgentPendingSnapshotV1, AgentProviderEventCommitV1,
    AgentProviderEventIdentityV1, AgentProviderGapV1, AgentProviderMessageIdV1,
    AgentProviderRuntimeFenceV1, AgentRecordV1, AgentRuntimeReplacementV1, AgentStartTurnIntentV1,
    AgentTimelineCursorV1, AgentTimelineEpochV1, AgentTimelineItemBodyV1, AgentTimelineItemDraftV1,
    AgentTimelineItemIdV1, AgentTimelineLifecycleStateV1, AgentTimelineMutationV1,
    AgentTimelineReadDirectionV1, AgentTimelineReadRequestV1, AgentTimelineReadV1,
    AgentTimelineStore, AgentTimelineStreamIdV1, AgentTimelineTextFragmentV1,
    AgentTimelineTextKindV1, AgentTurnEffectStateV1, AgentTurnIdV1, DomainStore,
    DomainStoreErrorV1, MAX_AGENT_PENDING_REQUESTS_V1, MAX_AGENT_TIMELINE_LIVE_TEXT_HEADS_V1,
    PROVIDER_COMPACTION_HISTORY_BOUNDARY_V1, ProjectIdV1, ProjectRecordV1, ProviderIdV1,
    RuntimeKindIdV1, SessionBindingRecordV1, WorkspaceIdV1, WorkspaceRecordV1,
};
use serde_json::json;
use sqlx::{Connection, SqliteConnection};
use tempfile::TempDir;

use super::SqliteDomainStore;
use super::schema::{downgrade_workflow_launch_fixture_to_v31, writable_connect_options};

#[path = "child_result_notice_tests.rs"]
mod child_result_notices;
#[path = "agent_continuation_tests.rs"]
mod continuation;
#[path = "agent_failure_tests.rs"]
mod failure;
#[path = "agent_goal_tests.rs"]
mod goals;
#[path = "agent_history_continuation_tests.rs"]
mod history_continuation;
#[path = "agent_history_settle_tests.rs"]
mod history_settle;
#[path = "agent_queue_tests.rs"]
mod queue;
#[path = "agent_recovery_tests.rs"]
mod recovery;
#[path = "remote_message_notice_tests.rs"]
mod remote_message_notices;
#[path = "tool_call_input_tests.rs"]
mod tool_call_input;
#[path = "agent_unread_message_tests.rs"]
mod unread_message;
#[path = "write_receipt_tests.rs"]
mod write_receipts;

#[tokio::test]
async fn canceled_effect_completion_rolls_back_before_reusing_its_connection() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("cancel-completion.sqlite");
    let mut store = provision(&path).await;
    let intent = start_turn();
    store.record_agent_turn_intent(&intent, None).await.unwrap();
    store.pool.close().await;
    store.pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(writable_connect_options(&path))
        .await
        .unwrap();

    // Pause SQLite at the actual receipt update, before its transaction commits.
    let (observed, observation) = tokio::sync::oneshot::channel();
    let (release, released) = std::sync::mpsc::channel();
    let mut observed = Some(observed);
    let mut connection = store.pool.acquire().await.unwrap();
    connection
        .lock_handle()
        .await
        .unwrap()
        .set_update_hook(move |update| {
            if update.table == "agent_turn_effects" {
                if let Some(observed) = observed.take() {
                    let _ = observed.send(());
                    let _ = released.recv();
                }
            }
        });
    drop(connection);
    let worker = store.clone();
    let completion = dure_app::AgentCompleteTurnEffectV1 {
        schema_version: 1,
        interaction_session_id: intent.interaction_session_id.clone(),
        runtime: intent.runtime.clone(),
        client_message_id: intent.client_message_id.clone(),
        state: AgentTurnEffectStateV1::Accepted,
        provider_receipt: Some(json!({"accepted": true})),
        updated_at_ms: 200,
    };
    let task = tokio::spawn(async move { worker.complete_agent_turn_effect(&completion).await });
    tokio::time::timeout(std::time::Duration::from_secs(3), observation)
        .await
        .unwrap()
        .unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    release.send(()).unwrap();
    let mut connection = store.pool.acquire().await.unwrap();
    connection.lock_handle().await.unwrap().remove_update_hook();
    drop(connection);

    // A canceled acknowledgment remains uncertain and cannot poison the next write.
    let replay = store.record_agent_turn_intent(&intent, None).await.unwrap();
    assert_eq!(replay.state, AgentTurnEffectStateV1::Uncertain);
    assert!(!replay.newly_prepared);
}

fn runtime(generation: u32) -> AgentProviderRuntimeFenceV1 {
    AgentProviderRuntimeFenceV1 {
        runtime_generation: format!("runtime-{generation}"),
        provider_epoch: format!("query-{generation}"),
    }
}

fn interaction_binding() -> AgentInteractionBindingV1 {
    AgentInteractionBindingV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
        agent_id: AgentIdV1::new("agent-1").unwrap(),
        provider_id: ProviderIdV1::new("provider.fake").unwrap(),
        execution_profile: AgentExecutionProfileV1::CredentialReference {
            reference_id: "credential.account-a".into(),
            credential_generation: Some("credential-generation-7".into()),
        },
        provider_conversation_ref: Some("conversation-1".into()),
        runtime: runtime(1),
        timeline_epoch: AgentTimelineEpochV1::new("timeline-epoch-1").unwrap(),
        binding_revision: 1,
        history_complete: true,
        created_at_ms: 100,
        updated_at_ms: 100,
    }
}

async fn provision(path: &std::path::Path) -> SqliteDomainStore {
    provision_with_binding(path, interaction_binding()).await
}

async fn provision_with_binding(
    path: &std::path::Path,
    binding: AgentInteractionBindingV1,
) -> SqliteDomainStore {
    let store = SqliteDomainStore::open(path).await.unwrap();
    store
        .upsert_project(&ProjectRecordV1 {
            project_id: ProjectIdV1::new("project-1").unwrap(),
            root_path: "/workspace/project".into(),
            display_name: "Project".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    store
        .upsert_workspace(&WorkspaceRecordV1 {
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            project_id: ProjectIdV1::new("project-1").unwrap(),
            root_path: "/workspace/project/.worktrees/agent-1".into(),
            base_commit_sha: None,
            created_at_ms: 2,
            updated_at_ms: 2,
        })
        .await
        .unwrap();
    store
        .upsert_agent(&AgentRecordV1 {
            agent_id: AgentIdV1::new("agent-1").unwrap(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: binding.provider_id.clone(),
            display_name: "Fake".into(),
            created_at_ms: 3,
            updated_at_ms: 3,
        })
        .await
        .unwrap();
    store
        .upsert_session_binding(&SessionBindingRecordV1 {
            agent_id: AgentIdV1::new("agent-1").unwrap(),
            runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
            session_id: "hmux-session-1".into(),
            provider_conversation_id: Some("conversation-1".into()),
            credential_reference_id: Some("credential.account-a".into()),
            binding_generation: 1,
            bound_at_ms: 4,
        })
        .await
        .unwrap();
    store.create_agent_interaction(&binding).await.unwrap();
    store
}

fn start_turn() -> AgentStartTurnIntentV1 {
    AgentStartTurnIntentV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
        runtime: runtime(1),
        turn_id: AgentTurnIdV1::new("turn-1").unwrap(),
        client_message_id: AgentClientMessageIdV1::new("client-message-1").unwrap(),
        input: "Hello durable world".into(),
        requested_at_ms: 110,
    }
}

fn provider_event(
    sequence: i64,
    mutations: Vec<AgentTimelineMutationV1>,
) -> AgentProviderEventCommitV1 {
    AgentProviderEventCommitV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
        event: AgentProviderEventIdentityV1 {
            runtime: runtime(1),
            sequence,
        },
        source_fingerprint: format!("fake-source-{sequence}"),
        mutations,
        recorded_at_ms: 120 + sequence,
    }
}

/// A recovery's replacement of runtime `source` by `target`, on the same
/// conversation.
fn replacement(source: u32, target: u32, revision: i64, at_ms: i64) -> AgentRuntimeReplacementV1 {
    AgentRuntimeReplacementV1 {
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
    }
}

fn session_lifecycle(
    item_id: &str,
    state: AgentTimelineLifecycleStateV1,
    created_at_ms: i64,
) -> AgentTimelineMutationV1 {
    AgentTimelineMutationV1::Append {
        item: AgentTimelineItemDraftV1 {
            item_id: AgentTimelineItemIdV1::new(item_id).unwrap(),
            turn_id: None,
            client_message_id: None,
            provider_message_id: None,
            body: AgentTimelineItemBodyV1::Lifecycle {
                state,
                detail: None,
            },
            created_at_ms,
        },
    }
}

fn pending_request() -> AgentPendingRequestDraftV1 {
    pending_request_with_id("permission-1")
}

fn pending_request_with_id(request_id: &str) -> AgentPendingRequestDraftV1 {
    AgentPendingRequestDraftV1 {
        request_id: AgentInteractionRequestIdV1::new(request_id).unwrap(),
        kind: AgentPendingRequestKindV1::Permission,
        turn_id: Some(AgentTurnIdV1::new("turn-1").unwrap()),
        client_message_id: AgentClientMessageIdV1::new("client-message-1").unwrap(),
        payload: json!({ "toolName": "Read", "path": "/workspace/file.txt" }),
        created_at_ms: 125,
    }
}

fn pending_answer_intent(
    request_id: &str,
    idempotency_key: &str,
    requested_at_ms: i64,
) -> AgentPendingAnswerIntentV1 {
    AgentPendingAnswerIntentV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
        runtime: runtime(1),
        request_id: AgentInteractionRequestIdV1::new(request_id).unwrap(),
        client_message_id: AgentClientMessageIdV1::new("client-message-1").unwrap(),
        idempotency_key: idempotency_key.into(),
        answer: json!({ "decision": "allow" }),
        requested_at_ms,
    }
}

async fn tail(store: &SqliteDomainStore) -> dure_app::AgentTimelinePageV1 {
    match store
        .read_agent_timeline(&AgentTimelineReadRequestV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
            direction: AgentTimelineReadDirectionV1::Tail,
            cursor: None,
            limit: 128,
        })
        .await
        .unwrap()
    {
        AgentTimelineReadV1::Page { page } => *page,
        AgentTimelineReadV1::Reset { .. } => panic!("tail read unexpectedly reset"),
    }
}

async fn read_page(
    store: &SqliteDomainStore,
    direction: AgentTimelineReadDirectionV1,
    cursor: Option<AgentTimelineCursorV1>,
    limit: usize,
) -> dure_app::AgentTimelinePageV1 {
    match store
        .read_agent_timeline(&AgentTimelineReadRequestV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
            direction,
            cursor,
            limit,
        })
        .await
        .unwrap()
    {
        AgentTimelineReadV1::Page { page } => *page,
        AgentTimelineReadV1::Reset { .. } => panic!("timeline read unexpectedly reset"),
    }
}

#[tokio::test]
async fn opening_store_installs_agent_timeline_authority() {
    let temp_dir = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(temp_dir.path().join("domain.sqlite"))
        .await
        .unwrap();

    let tables = sqlx::query_scalar::<_, String>(
        r#"
        SELECT name
        FROM sqlite_master
        WHERE type = 'table'
          AND name IN (
              'agent_interaction_sessions',
              'agent_timeline_rows',
              'agent_timeline_source_receipts',
              'agent_pending_requests'
          )
        ORDER BY name
        "#,
    )
    .fetch_all(&store.pool)
    .await
    .unwrap();

    assert_eq!(
        tables,
        vec![
            "agent_interaction_sessions",
            "agent_pending_requests",
            "agent_timeline_rows",
            "agent_timeline_source_receipts",
        ]
    );
}

#[tokio::test]
async fn durable_replay_survives_reopen_and_exact_provider_duplicates_do_not_resequence() {
    let temp_dir = TempDir::new().unwrap();
    let path = temp_dir.path().join("domain.sqlite");
    let store = provision(&path).await;
    let mut retried_binding = interaction_binding();
    retried_binding.created_at_ms = 900;
    retried_binding.updated_at_ms = 900;
    assert_eq!(
        store
            .create_agent_interaction(&retried_binding)
            .await
            .unwrap()
            .created_at_ms,
        100
    );
    let first = store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    assert!(first.newly_prepared);
    assert_eq!(first.state, AgentTurnEffectStateV1::Prepared);
    let mut retried_intent = start_turn();
    retried_intent.requested_at_ms = 999;
    let retry = store
        .record_agent_turn_intent(&retried_intent, None)
        .await
        .unwrap();
    assert!(!retry.newly_prepared);
    assert_eq!(retry.state, AgentTurnEffectStateV1::Uncertain);
    assert_eq!(retry.intent.requested_at_ms, 110);

    let delta = provider_event(
        1,
        vec![AgentTimelineMutationV1::AppendText {
            fragment: AgentTimelineTextFragmentV1 {
                stream_id: AgentTimelineStreamIdV1::new("assistant-message-1-block-0").unwrap(),
                item_id: AgentTimelineItemIdV1::new("assistant-item-1-block-0").unwrap(),
                kind: AgentTimelineTextKindV1::Assistant,
                fragment: "Hello from the provider".into(),
                turn_id: Some(AgentTurnIdV1::new("turn-1").unwrap()),
                client_message_id: Some(AgentClientMessageIdV1::new("client-message-1").unwrap()),
                provider_message_id: AgentProviderMessageIdV1::new("provider-message-1").unwrap(),
                observed_at_ms: 121,
            },
        }],
    );
    store.apply_agent_provider_event(&delta).await.unwrap();
    let before_reopen = tail(&store).await;
    assert_eq!(before_reopen.rows.len(), 2);
    assert_eq!(before_reopen.live_text.len(), 1);
    store.close().await;

    let reopened = SqliteDomainStore::open(&path).await.unwrap();
    let duplicate = reopened.apply_agent_provider_event(&delta).await.unwrap();
    assert!(duplicate.duplicate);
    assert!(!duplicate.timeline_changed);
    assert!(!duplicate.pending_changed);
    assert!(!duplicate.live_text_changed);
    assert_eq!(duplicate.provider_cursor.committed_through_sequence, 1);
    reopened
        .apply_agent_provider_event(&provider_event(
            2,
            vec![AgentTimelineMutationV1::FinishTextForProviderMessage {
                provider_message_id: AgentProviderMessageIdV1::new("provider-message-1").unwrap(),
                finished_at_ms: 130,
                recorded_answer: None,
            }],
        ))
        .await
        .unwrap();
    let after_reopen = tail(&reopened).await;
    assert_eq!(after_reopen.rows.len(), 3);
    assert!(after_reopen.live_text.is_empty());
    assert_eq!(
        after_reopen.binding.execution_profile,
        interaction_binding().execution_profile
    );
    assert_eq!(after_reopen.final_cursor.sequence, 3);
}

#[tokio::test]
async fn bounded_tail_reports_the_active_turn_after_its_start_row_is_trimmed() {
    let temp_dir = TempDir::new().unwrap();
    let store = provision(&temp_dir.path().join("domain.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();

    for sequence in 1..=128 {
        store
            .apply_agent_provider_event(&provider_event(
                sequence,
                vec![AgentTimelineMutationV1::Append {
                    item: AgentTimelineItemDraftV1 {
                        item_id: AgentTimelineItemIdV1::new(format!("reasoning-{sequence}"))
                            .unwrap(),
                        turn_id: Some(AgentTurnIdV1::new("turn-1").unwrap()),
                        client_message_id: Some(
                            AgentClientMessageIdV1::new("client-message-1").unwrap(),
                        ),
                        provider_message_id: Some(
                            AgentProviderMessageIdV1::new(format!("provider-message-{sequence}"))
                                .unwrap(),
                        ),
                        body: AgentTimelineItemBodyV1::Reasoning {
                            text: format!("step {sequence}"),
                        },
                        created_at_ms: 200 + sequence,
                    },
                }],
            ))
            .await
            .unwrap();
    }

    let active = tail(&store).await;
    assert_eq!(active.rows.len(), 128);
    assert!(active.rows.iter().all(|row| {
        !matches!(
            row.item.body,
            AgentTimelineItemBodyV1::Lifecycle {
                state: dure_app::AgentTimelineLifecycleStateV1::TurnStarted,
                ..
            }
        )
    }));
    assert_eq!(
        active.active_turn,
        Some(dure_app::AgentTimelineActiveTurnV1 {
            turn_id: AgentTurnIdV1::new("turn-1").unwrap(),
            client_message_id: AgentClientMessageIdV1::new("client-message-1").unwrap(),
        })
    );

    store
        .apply_agent_provider_event(&provider_event(
            129,
            vec![AgentTimelineMutationV1::Append {
                item: AgentTimelineItemDraftV1 {
                    item_id: AgentTimelineItemIdV1::new("other-turn-terminal").unwrap(),
                    turn_id: Some(AgentTurnIdV1::new("other-turn").unwrap()),
                    client_message_id: Some(
                        AgentClientMessageIdV1::new("other-client-message").unwrap(),
                    ),
                    provider_message_id: None,
                    body: AgentTimelineItemBodyV1::Lifecycle {
                        state: dure_app::AgentTimelineLifecycleStateV1::TurnCompleted,
                        detail: None,
                    },
                    created_at_ms: 400,
                },
            }],
        ))
        .await
        .unwrap();
    assert_eq!(tail(&store).await.active_turn, active.active_turn);

    store
        .apply_agent_provider_event(&provider_event(
            130,
            vec![AgentTimelineMutationV1::Append {
                item: AgentTimelineItemDraftV1 {
                    item_id: AgentTimelineItemIdV1::new("turn-terminal").unwrap(),
                    turn_id: Some(AgentTurnIdV1::new("turn-1").unwrap()),
                    client_message_id: Some(
                        AgentClientMessageIdV1::new("client-message-1").unwrap(),
                    ),
                    provider_message_id: None,
                    body: AgentTimelineItemBodyV1::Lifecycle {
                        state: dure_app::AgentTimelineLifecycleStateV1::TurnCompleted,
                        detail: None,
                    },
                    created_at_ms: 401,
                },
            }],
        ))
        .await
        .unwrap();
    assert_eq!(tail(&store).await.active_turn, None);
}

#[tokio::test]
async fn active_turn_ends_at_the_runtime_session_boundary() {
    let temp_dir = TempDir::new().unwrap();
    let spawned = provision(&temp_dir.path().join("spawned.sqlite")).await;
    spawned
        .apply_agent_provider_event(&provider_event(
            1,
            vec![session_lifecycle(
                "session-down",
                AgentTimelineLifecycleStateV1::SessionExited,
                100,
            )],
        ))
        .await
        .unwrap();
    spawned
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    spawned
        .apply_agent_provider_event(&provider_event(
            2,
            vec![session_lifecycle(
                "session-spawned",
                AgentTimelineLifecycleStateV1::SessionReady,
                120,
            )],
        ))
        .await
        .unwrap();
    assert!(tail(&spawned).await.active_turn.is_some());
    spawned
        .apply_agent_provider_event(&provider_event(
            3,
            vec![session_lifecycle(
                "session-ended",
                AgentTimelineLifecycleStateV1::SessionExited,
                130,
            )],
        ))
        .await
        .unwrap();
    assert_eq!(tail(&spawned).await.active_turn, None);

    let warm = provision(&temp_dir.path().join("warm.sqlite")).await;
    warm.apply_agent_provider_event(&provider_event(
        1,
        vec![session_lifecycle(
            "session-ready",
            AgentTimelineLifecycleStateV1::SessionReady,
            100,
        )],
    ))
    .await
    .unwrap();
    warm.record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    warm.apply_agent_provider_event(&provider_event(
        2,
        vec![session_lifecycle(
            "session-replaced",
            AgentTimelineLifecycleStateV1::SessionReady,
            120,
        )],
    ))
    .await
    .unwrap();
    assert_eq!(tail(&warm).await.active_turn, None);
}

/// hebbianai/dure#807: a launch can learn it is up from more than one event.
/// The first one starts the session; while the timeline reads as running, a
/// later one adds nothing, which an open turn would read as its runtime being
/// replaced. After an exit, the next start counts again.
#[tokio::test]
async fn a_session_starts_once_while_the_timeline_reads_as_running() {
    let temp_dir = TempDir::new().unwrap();
    let store = provision(&temp_dir.path().join("domain.sqlite")).await;
    let start = |item_id: &str, created_at_ms| {
        let AgentTimelineMutationV1::Append { item } = session_lifecycle(
            item_id,
            AgentTimelineLifecycleStateV1::SessionReady,
            created_at_ms,
        ) else {
            unreachable!()
        };
        AgentTimelineMutationV1::StartSession { item }
    };
    let session_states = |page: dure_app::AgentTimelinePageV1| {
        page.rows
            .into_iter()
            .filter_map(|row| match row.item.body {
                AgentTimelineItemBodyV1::Lifecycle { state, .. } => Some(state),
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    let first = store
        .apply_agent_provider_event(&provider_event(1, vec![start("bound", 121)]))
        .await
        .unwrap();
    assert!(first.timeline_changed);
    let second = store
        .apply_agent_provider_event(&provider_event(2, vec![start("initialized", 122)]))
        .await
        .unwrap();
    assert!(!second.timeline_changed);
    store
        .apply_agent_provider_event(&provider_event(
            3,
            vec![session_lifecycle(
                "exited",
                AgentTimelineLifecycleStateV1::SessionExited,
                123,
            )],
        ))
        .await
        .unwrap();
    store
        .apply_agent_provider_event(&provider_event(4, vec![start("relaunched", 124)]))
        .await
        .unwrap();
    assert_eq!(
        session_states(tail(&store).await),
        [
            AgentTimelineLifecycleStateV1::SessionReady,
            AgentTimelineLifecycleStateV1::SessionExited,
            AgentTimelineLifecycleStateV1::SessionReady,
        ]
    );

    let mut not_a_start = provider_event(5, vec![start("not-a-start", 125)]);
    let AgentTimelineMutationV1::StartSession { item } = &mut not_a_start.mutations[0] else {
        unreachable!()
    };
    item.body = AgentTimelineItemBodyV1::Lifecycle {
        state: AgentTimelineLifecycleStateV1::TurnStarted,
        detail: None,
    };
    assert!(matches!(
        store.apply_agent_provider_event(&not_a_start).await,
        Err(DomainStoreErrorV1::InvalidRecord { .. })
    ));
}

/// hebbianai/dure#2836: Claude begins a turn by itself when a background task
/// reports back. The store starts that turn unless one is active, and reads
/// it as running until it ends: a prompt sent meanwhile steers it rather than
/// starting a second. A prompt's turn the store admitted first holds the
/// provider's, whose start then adds nothing.
#[tokio::test]
async fn a_turn_its_provider_began_runs_unless_a_turn_is_active() {
    let temp_dir = TempDir::new().unwrap();
    let store = provision(&temp_dir.path().join("domain.sqlite")).await;
    let turn_row = |item_id: &str, turn: &str, state, created_at_ms| AgentTimelineItemDraftV1 {
        item_id: AgentTimelineItemIdV1::new(item_id).unwrap(),
        turn_id: Some(AgentTurnIdV1::new(turn).unwrap()),
        client_message_id: Some(AgentClientMessageIdV1::new(turn).unwrap()),
        provider_message_id: None,
        body: AgentTimelineItemBodyV1::Lifecycle {
            state,
            detail: None,
        },
        created_at_ms,
    };
    let own = |item_id: &str, turn: &str| AgentTimelineMutationV1::StartTurn {
        item: turn_row(
            item_id,
            turn,
            AgentTimelineLifecycleStateV1::TurnStarted,
            130,
        ),
    };
    // The bridge ends a turn under its client message alone.
    let ended = |item_id: &str, turn: &str| AgentTimelineMutationV1::Append {
        item: AgentTimelineItemDraftV1 {
            turn_id: None,
            ..turn_row(
                item_id,
                turn,
                AgentTimelineLifecycleStateV1::TurnCompleted,
                135,
            )
        },
    };
    let active = |page: dure_app::AgentTimelinePageV1| {
        page.active_turn
            .map(|turn| turn.client_message_id.as_str().to_owned())
    };
    store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![session_lifecycle(
                "session-ready",
                AgentTimelineLifecycleStateV1::SessionReady,
                100,
            )],
        ))
        .await
        .unwrap();

    let started = store
        .apply_agent_provider_event(&provider_event(
            2,
            vec![own("own-start-1", "provider-turn-1")],
        ))
        .await
        .unwrap();
    assert!(started.timeline_changed);
    assert_eq!(
        active(tail(&store).await).as_deref(),
        Some("provider-turn-1")
    );
    assert!(matches!(
        store.record_agent_turn_intent(&start_turn(), None).await,
        Err(DomainStoreErrorV1::IdentityConflict { .. })
    ));
    let steer = AgentStartTurnIntentV1 {
        turn_id: AgentTurnIdV1::new("provider-turn-1").unwrap(),
        ..start_turn()
    };
    store.record_agent_steer_intent(&steer, None).await.unwrap();
    store
        .apply_agent_provider_event(&provider_event(
            3,
            vec![ended("own-end-1", "provider-turn-1")],
        ))
        .await
        .unwrap();
    assert_eq!(active(tail(&store).await), None);

    let prompt = AgentStartTurnIntentV1 {
        turn_id: AgentTurnIdV1::new("turn-2").unwrap(),
        client_message_id: AgentClientMessageIdV1::new("client-message-2").unwrap(),
        requested_at_ms: 140,
        ..start_turn()
    };
    store.record_agent_turn_intent(&prompt, None).await.unwrap();
    let held = store
        .apply_agent_provider_event(&provider_event(
            4,
            vec![own("own-start-2", "provider-turn-2")],
        ))
        .await
        .unwrap();
    assert!(!held.timeline_changed);
    assert_eq!(
        active(tail(&store).await).as_deref(),
        Some("client-message-2")
    );

    let mut unnamed = provider_event(5, vec![own("unnamed-start", "provider-turn-3")]);
    let AgentTimelineMutationV1::StartTurn { item } = &mut unnamed.mutations[0] else {
        unreachable!()
    };
    item.turn_id = None;
    assert!(matches!(
        store.apply_agent_provider_event(&unnamed).await,
        Err(DomainStoreErrorV1::InvalidRecord { .. })
    ));
}

/// What stays true until the provider says otherwise is kept when it changed:
/// beside the newest evidence of its own namespace and kind, whatever else the
/// timeline holds since.
#[tokio::test]
async fn a_change_is_recorded_only_beside_the_newest_evidence_of_its_kind() {
    let temp_dir = TempDir::new().unwrap();
    let store = provision(&temp_dir.path().join("domain.sqlite")).await;
    let change = |sequence, namespace: &str, kind: &str, value: serde_json::Value| {
        provider_event(
            sequence,
            vec![AgentTimelineMutationV1::RecordChange {
                item: AgentTimelineItemDraftV1 {
                    item_id: AgentTimelineItemIdV1::new(format!("change-{sequence}")).unwrap(),
                    turn_id: None,
                    client_message_id: None,
                    provider_message_id: None,
                    body: AgentTimelineItemBodyV1::ProviderEvidence {
                        namespace: namespace.into(),
                        kind: kind.into(),
                        value,
                    },
                    created_at_ms: 120 + sequence,
                },
                unsaid: serde_json::json!({"count": 0}),
            }],
        )
    };
    for (sequence, namespace, kind, count, recorded) in [
        (1, "provider.codex", "hooks_skipped", 0, false),
        (2, "provider.codex", "hooks_skipped", 2, true),
        (3, "provider.codex", "other_kind", 1, true),
        (4, "provider.other", "hooks_skipped", 1, true),
        (5, "provider.codex", "hooks_skipped", 2, false),
        (6, "provider.codex", "hooks_skipped", 0, true),
        (7, "provider.codex", "hooks_skipped", 0, false),
        (8, "provider.codex", "hooks_skipped", 2, true),
    ] {
        let applied = store
            .apply_agent_provider_event(&change(
                sequence,
                namespace,
                kind,
                serde_json::json!({"count": count}),
            ))
            .await
            .unwrap();
        assert_eq!(applied.timeline_changed, recorded, "event {sequence}");
    }

    let mut not_evidence = change(9, "provider.codex", "hooks_skipped", serde_json::json!({}));
    let AgentTimelineMutationV1::RecordChange { item, .. } = &mut not_evidence.mutations[0] else {
        unreachable!()
    };
    item.body = AgentTimelineItemBodyV1::Lifecycle {
        state: AgentTimelineLifecycleStateV1::SessionReady,
        detail: None,
    };
    assert!(matches!(
        store.apply_agent_provider_event(&not_evidence).await,
        Err(DomainStoreErrorV1::InvalidRecord { .. })
    ));
}

#[tokio::test]
async fn history_reconciliation_atomically_extends_and_finishes_live_assistant_text() {
    let temp_dir = TempDir::new().unwrap();
    let store = provision(&temp_dir.path().join("domain.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let fragment = |text: &str, observed_at_ms| AgentTimelineTextFragmentV1 {
        stream_id: AgentTimelineStreamIdV1::new("assistant-message-1-block-0").unwrap(),
        item_id: AgentTimelineItemIdV1::new("assistant-item-1-block-0").unwrap(),
        kind: AgentTimelineTextKindV1::Assistant,
        fragment: text.into(),
        turn_id: Some(AgentTurnIdV1::new("turn-1").unwrap()),
        client_message_id: Some(AgentClientMessageIdV1::new("client-message-1").unwrap()),
        provider_message_id: AgentProviderMessageIdV1::new("provider-message-1").unwrap(),
        observed_at_ms,
    };
    store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![AgentTimelineMutationV1::AppendText {
                fragment: fragment("hel", 121),
            }],
        ))
        .await
        .unwrap();

    store
        .apply_agent_provider_event(&provider_event(
            2,
            vec![
                AgentTimelineMutationV1::AppendText {
                    fragment: fragment("lo", 122),
                },
                AgentTimelineMutationV1::FinishTextForProviderMessage {
                    provider_message_id: AgentProviderMessageIdV1::new("provider-message-1")
                        .unwrap(),
                    finished_at_ms: 122,
                    recorded_answer: None,
                },
            ],
        ))
        .await
        .unwrap();

    let page = tail(&store).await;
    assert!(page.live_text.is_empty());
    assert!(page.rows.iter().any(|row| {
        matches!(
            &row.item.body,
            AgentTimelineItemBodyV1::Message {
                role: dure_app::AgentTimelineMessageRoleV1::Assistant,
                markdown,
            } if markdown == "hello"
        )
    }));
}

/// A runtime replaced in the middle of a turn keeps what that turn had
/// streamed (#2583): its answer and reasoning become rows before the row that
/// says the turn was cut off. Tool input cut off midway says nothing whole and
/// is not kept. Before, the replacement dropped all of it.
#[tokio::test]
async fn a_replacement_keeps_the_answer_its_cut_turn_had_streamed() {
    let temp_dir = TempDir::new().unwrap();
    let store = provision(&temp_dir.path().join("domain.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let fragment = |key: &str, kind, text: &str| AgentTimelineMutationV1::AppendText {
        fragment: AgentTimelineTextFragmentV1 {
            stream_id: AgentTimelineStreamIdV1::new(format!("{key}-stream")).unwrap(),
            item_id: AgentTimelineItemIdV1::new(format!("{key}-item")).unwrap(),
            kind,
            fragment: text.into(),
            turn_id: Some(AgentTurnIdV1::new("turn-1").unwrap()),
            client_message_id: Some(AgentClientMessageIdV1::new("client-message-1").unwrap()),
            provider_message_id: AgentProviderMessageIdV1::new(format!("{key}-message")).unwrap(),
            observed_at_ms: 121,
        },
    };
    store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![
                fragment(
                    "reasoning",
                    AgentTimelineTextKindV1::Reasoning,
                    "Thinking it over",
                ),
                fragment(
                    "answer",
                    AgentTimelineTextKindV1::Assistant,
                    "Half an answer",
                ),
                fragment(
                    "tool",
                    AgentTimelineTextKindV1::ToolInput,
                    "{\"path\": \"src/",
                ),
            ],
        ))
        .await
        .unwrap();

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
            replaced_at_ms: 130,
            target_provider_id: None,
        })
        .await
        .unwrap();

    let page = tail(&store).await;
    assert!(page.live_text.is_empty());
    let kept = page
        .rows
        .iter()
        .filter_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::Message {
                role: dure_app::AgentTimelineMessageRoleV1::Assistant,
                markdown,
            } => Some(format!("answer: {markdown}")),
            AgentTimelineItemBodyV1::Reasoning { text } => Some(format!("reasoning: {text}")),
            AgentTimelineItemBodyV1::ToolInput { json_text } => Some(format!("tool: {json_text}")),
            AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::TurnFailed,
                detail,
            } => Some(format!("failed: {}", detail.as_deref().unwrap_or(""))),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        kept,
        [
            "answer: Half an answer",
            "reasoning: Thinking it over",
            "failed: runtime_replaced"
        ]
    );
}

/// Most providers don't say when they asked. Their open request reads as
/// begun when it was recorded, also after the provider named it again
/// (#4149).
#[tokio::test]
async fn an_undated_request_began_when_it_was_recorded() {
    let temp_dir = TempDir::new().unwrap();
    let store = provision(&temp_dir.path().join("domain.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let undated = AgentPendingRequestDraftV1 {
        created_at_ms: 0,
        ..pending_request()
    };
    let put = || {
        vec![AgentTimelineMutationV1::PutPending {
            request: undated.clone(),
        }]
    };
    let mut first = provider_event(1, put());
    first.recorded_at_ms = 5_000;
    store.apply_agent_provider_event(&first).await.unwrap();
    let mut again = provider_event(2, put());
    again.recorded_at_ms = 9_000;
    store.apply_agent_provider_event(&again).await.unwrap();
    let open = tail(&store).await.pending_requests;
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].request.created_at_ms, 5_000);
}

#[tokio::test]
async fn pending_snapshots_converge_and_runtime_replacement_fences_stale_answers_and_events() {
    let temp_dir = TempDir::new().unwrap();
    let store = provision(&temp_dir.path().join("domain.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![AgentTimelineMutationV1::PutPending {
                request: pending_request(),
            }],
        ))
        .await
        .unwrap();
    store
        .reconcile_agent_pending_snapshot(&AgentPendingSnapshotV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
            runtime: runtime(1),
            observed_through_sequence: 1,
            requests: vec![pending_request()],
            observed_at_ms: 130,
        })
        .await
        .unwrap();
    assert_eq!(tail(&store).await.pending_requests.len(), 1);
    store
        .apply_agent_provider_event(&provider_event(2, vec![]))
        .await
        .unwrap();
    store
        .reconcile_agent_pending_snapshot(&AgentPendingSnapshotV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
            runtime: runtime(1),
            observed_through_sequence: 2,
            requests: vec![],
            observed_at_ms: 135,
        })
        .await
        .unwrap();
    assert!(tail(&store).await.pending_requests.is_empty());

    let replacement_request = AgentRuntimeReplacementV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
        expected_binding_revision: 1,
        source: runtime(1),
        source_execution_profile: interaction_binding().execution_profile,
        target: runtime(2),
        target_execution_profile: AgentExecutionProfileV1::ProviderDefault,
        provider_conversation_ref: Some("conversation-1".into()),
        replaced_at_ms: 140,
        target_provider_id: None,
    };
    let replacement = store
        .replace_agent_interaction_runtime(&replacement_request)
        .await
        .unwrap();
    assert_eq!(replacement.runtime, runtime(2));
    assert_eq!(
        replacement.execution_profile,
        AgentExecutionProfileV1::ProviderDefault
    );
    let mut retried_replacement = replacement_request;
    retried_replacement.replaced_at_ms = 999;
    assert_eq!(
        store
            .replace_agent_interaction_runtime(&retried_replacement)
            .await
            .unwrap(),
        replacement
    );
    assert_eq!(
        store
            .record_agent_turn_intent(&start_turn(), None)
            .await
            .unwrap()
            .state,
        AgentTurnEffectStateV1::Uncertain
    );
    assert!(tail(&store).await.pending_requests.is_empty());

    let stale_answer = store
        .prepare_agent_pending_answer(&AgentPendingAnswerIntentV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
            runtime: runtime(1),
            request_id: AgentInteractionRequestIdV1::new("permission-1").unwrap(),
            client_message_id: AgentClientMessageIdV1::new("client-message-1").unwrap(),
            idempotency_key: "answer-1".into(),
            answer: json!({ "decision": "allow" }),
            requested_at_ms: 141,
        })
        .await
        .unwrap_err();
    assert!(matches!(
        stale_answer,
        DomainStoreErrorV1::IdentityConflict { .. }
    ));
    let stale_event = store
        .apply_agent_provider_event(&provider_event(3, vec![]))
        .await
        .unwrap_err();
    assert!(matches!(
        stale_event,
        DomainStoreErrorV1::IdentityConflict { .. }
    ));

    let new_runtime_event = AgentProviderEventCommitV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
        event: AgentProviderEventIdentityV1 {
            runtime: runtime(2),
            sequence: 1,
        },
        source_fingerprint: "fake-source-runtime-2-1".into(),
        mutations: vec![],
        recorded_at_ms: 142,
    };
    assert_eq!(
        store
            .apply_agent_provider_event(&new_runtime_event)
            .await
            .unwrap()
            .provider_cursor
            .committed_through_sequence,
        1
    );
}

/// A phone's Allow names the request by its ID and says that its card showed
/// the files, not which (`AllowShown::files`). That holds only while nothing
/// else can ever wait under that ID, not even once the request is settled or
/// another runtime has taken over.
#[tokio::test]
async fn a_request_never_changes_under_its_id() {
    let temp_dir = TempDir::new().unwrap();
    let store = provision(&temp_dir.path().join("domain.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let put = |sequence, request| {
        provider_event(
            sequence,
            vec![AgentTimelineMutationV1::PutPending { request }],
        )
    };
    let snapshot = |sequence, requests| AgentPendingSnapshotV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
        runtime: runtime(1),
        observed_through_sequence: sequence,
        requests,
        observed_at_ms: 130,
    };
    let changed = || AgentPendingRequestDraftV1 {
        payload: json!({ "toolName": "Read", "path": "/elsewhere/file.txt" }),
        ..pending_request()
    };
    let refused = |error| matches!(error, DomainStoreErrorV1::IdentityConflict { .. });
    store
        .apply_agent_provider_event(&put(1, pending_request()))
        .await
        .unwrap();

    let replayed = store.apply_agent_provider_event(&put(2, changed())).await;
    assert!(refused(replayed.unwrap_err()));
    let observed = store
        .reconcile_agent_pending_snapshot(&snapshot(1, vec![changed()]))
        .await;
    assert!(refused(observed.unwrap_err()));
    let waiting = tail(&store).await.pending_requests;
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].request.payload, pending_request().payload);

    store
        .reconcile_agent_pending_snapshot(&snapshot(1, vec![]))
        .await
        .unwrap();
    let replayed = store.apply_agent_provider_event(&put(2, changed())).await;
    assert!(refused(replayed.unwrap_err()));
    let observed = store
        .reconcile_agent_pending_snapshot(&snapshot(1, vec![changed()]))
        .await;
    assert!(refused(observed.unwrap_err()));

    store
        .replace_agent_interaction_runtime(&AgentRuntimeReplacementV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
            expected_binding_revision: 1,
            source: runtime(1),
            source_execution_profile: interaction_binding().execution_profile,
            target: runtime(2),
            target_execution_profile: interaction_binding().execution_profile,
            provider_conversation_ref: Some("conversation-1".into()),
            replaced_at_ms: 140,
            target_provider_id: None,
        })
        .await
        .unwrap();
    let mut taken_over = put(1, changed());
    taken_over.event.runtime = runtime(2);
    let replayed = store.apply_agent_provider_event(&taken_over).await;
    assert!(refused(replayed.unwrap_err()));
    let observed = store
        .reconcile_agent_pending_snapshot(&AgentPendingSnapshotV1 {
            runtime: runtime(2),
            ..snapshot(0, vec![changed()])
        })
        .await;
    assert!(refused(observed.unwrap_err()));
    assert!(tail(&store).await.pending_requests.is_empty());
}

#[tokio::test]
async fn host_gap_is_durable_visible_and_advances_the_exact_source_cursor() {
    let temp_dir = TempDir::new().unwrap();
    let store = provision(&temp_dir.path().join("domain.sqlite")).await;
    store
        .apply_agent_provider_event(&provider_event(1, vec![]))
        .await
        .unwrap();
    let gap = AgentProviderGapV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
        runtime: runtime(1),
        requested_after_sequence: 1,
        dropped_through_sequence: 3,
        observed_at_ms: 130,
    };
    let receipt = store.record_agent_provider_gap(&gap).await.unwrap();
    assert_eq!(receipt.provider_cursor.committed_through_sequence, 3);
    assert!(
        store
            .record_agent_provider_gap(&gap)
            .await
            .unwrap()
            .duplicate
    );
    store
        .apply_agent_provider_event(&provider_event(4, vec![]))
        .await
        .unwrap();
    let page = tail(&store).await;
    assert!(!page.binding.history_complete);
    assert_eq!(page.rows.len(), 1);
    assert!(matches!(
        page.rows[0].item.body,
        dure_app::AgentTimelineItemBodyV1::HistoryBoundary { .. }
    ));
}

fn history_item(id: &str, role: dure_app::AgentTimelineMessageRoleV1) -> AgentTimelineItemDraftV1 {
    AgentTimelineItemDraftV1 {
        item_id: AgentTimelineItemIdV1::new(id).unwrap(),
        turn_id: None,
        client_message_id: None,
        provider_message_id: None,
        body: AgentTimelineItemBodyV1::Message {
            role,
            markdown: format!("history {id}"),
        },
        created_at_ms: 0,
    }
}

#[tokio::test]
async fn complete_history_seeds_after_hidden_rows_without_advancing_the_live_cursor() {
    let temp_dir = TempDir::new().unwrap();
    let mut binding = interaction_binding();
    binding.history_complete = false;
    let store = provision_with_binding(&temp_dir.path().join("domain.sqlite"), binding).await;
    store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![
                AgentTimelineMutationV1::Append {
                    item: AgentTimelineItemDraftV1 {
                        item_id: AgentTimelineItemIdV1::new("hidden-lifecycle").unwrap(),
                        turn_id: None,
                        client_message_id: None,
                        provider_message_id: None,
                        body: AgentTimelineItemBodyV1::Lifecycle {
                            state: dure_app::AgentTimelineLifecycleStateV1::SessionExited,
                            detail: Some(json!({ "code": 0, "signal": null }).to_string()),
                        },
                        created_at_ms: 110,
                    },
                },
                AgentTimelineMutationV1::Append {
                    item: AgentTimelineItemDraftV1 {
                        item_id: AgentTimelineItemIdV1::new("hidden-evidence").unwrap(),
                        turn_id: None,
                        client_message_id: None,
                        provider_message_id: None,
                        body: AgentTimelineItemBodyV1::ProviderEvidence {
                            namespace: "provider.fake".into(),
                            kind: "hook".into(),
                            value: json!({}),
                        },
                        created_at_ms: 111,
                    },
                },
            ],
        ))
        .await
        .unwrap();
    let incomplete = store
        .agent_interaction(&AgentInteractionSessionIdV1::new("interaction-1").unwrap())
        .await
        .unwrap()
        .unwrap();
    let snapshot = AgentHistorySnapshotV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        binding: incomplete,
        items: vec![
            history_item("history-user", dure_app::AgentTimelineMessageRoleV1::User),
            history_item(
                "history-assistant",
                dure_app::AgentTimelineMessageRoleV1::Assistant,
            ),
        ],
        observed_at_ms: 120,
        held_history_end: None,
    };
    let receipt = store.reconcile_agent_history(&snapshot).await.unwrap();
    assert!(receipt.binding.history_complete);
    assert!(receipt.newly_completed);
    assert_eq!(
        store
            .agent_provider_cursor(
                &AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
                &runtime(1),
            )
            .await
            .unwrap()
            .committed_through_sequence,
        1
    );
    let replay = store.reconcile_agent_history(&snapshot).await.unwrap();
    assert!(!replay.newly_completed);
    assert!(!replay.timeline_changed);
    let page = tail(&store).await;
    assert_eq!(page.rows.len(), 4);
    assert!(matches!(
        page.rows[2].item.body,
        AgentTimelineItemBodyV1::Message { .. }
    ));
    assert!(matches!(
        page.rows[3].item.body,
        AgentTimelineItemBodyV1::Message { .. }
    ));
}

#[tokio::test]
async fn empty_exact_history_completes_without_rows_or_live_cursor_movement() {
    let temp_dir = TempDir::new().unwrap();
    let mut binding = interaction_binding();
    binding.history_complete = false;
    let store = provision_with_binding(&temp_dir.path().join("domain.sqlite"), binding).await;
    let current = store
        .agent_interaction(&AgentInteractionSessionIdV1::new("interaction-1").unwrap())
        .await
        .unwrap()
        .unwrap();
    let receipt = store
        .reconcile_agent_history(&AgentHistorySnapshotV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            binding: current,
            items: Vec::new(),
            observed_at_ms: 120,
            held_history_end: None,
        })
        .await
        .unwrap();
    assert!(receipt.binding.history_complete);
    assert!(receipt.newly_completed);
    assert!(!receipt.timeline_changed);
    let page = tail(&store).await;
    assert!(page.rows.is_empty());
    assert_eq!(
        store
            .agent_provider_cursor(
                &AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
                &runtime(1),
            )
            .await
            .unwrap()
            .committed_through_sequence,
        0
    );
}

fn history_boundary_item(reason: &str, dropped_through: i64) -> AgentTimelineItemDraftV1 {
    AgentTimelineItemDraftV1 {
        item_id: AgentTimelineItemIdV1::new("history-boundary").unwrap(),
        turn_id: None,
        client_message_id: None,
        provider_message_id: None,
        body: AgentTimelineItemBodyV1::HistoryBoundary {
            reason: reason.into(),
            requested_after_provider_sequence: 0,
            dropped_through_provider_sequence: dropped_through,
        },
        created_at_ms: 0,
    }
}

/// A conversation past the snapshot bounds seeds its newest window: the rows
/// show behind their boundary, the history stays incomplete, and a replay
/// never seeds it twice. A later runtime continues the timeline instead.
#[tokio::test]
async fn windowed_history_seeds_behind_its_boundary_and_stays_incomplete() {
    let temp_dir = TempDir::new().unwrap();
    let mut binding = interaction_binding();
    binding.history_complete = false;
    let store = provision_with_binding(&temp_dir.path().join("domain.sqlite"), binding).await;
    let interaction_session_id = AgentInteractionSessionIdV1::new("interaction-1").unwrap();
    let current = store
        .agent_interaction(&interaction_session_id)
        .await
        .unwrap()
        .unwrap();
    let snapshot = AgentHistorySnapshotV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        binding: current,
        items: vec![
            history_boundary_item("provider_history_truncated", 40),
            history_item("history-user", dure_app::AgentTimelineMessageRoleV1::User),
            history_item(
                "history-assistant",
                dure_app::AgentTimelineMessageRoleV1::Assistant,
            ),
        ],
        observed_at_ms: 120,
        held_history_end: None,
    };
    assert!(snapshot.omits_older_history());

    let receipt = store.reconcile_agent_history(&snapshot).await.unwrap();
    assert!(!receipt.binding.history_complete);
    assert!(!receipt.newly_completed);
    assert!(receipt.timeline_changed);
    assert_eq!(
        store
            .agent_history_hydration_authority(&interaction_session_id)
            .await
            .unwrap()
            .disposition,
        AgentHistoryHydrationDispositionV1::Continuable
    );
    let replay = store.reconcile_agent_history(&snapshot).await.unwrap();
    assert!(!replay.timeline_changed);
    assert!(!replay.binding.history_complete);

    let page = tail(&store).await;
    assert!(!page.binding.history_complete);
    assert_eq!(page.rows.len(), 3, "each history row is seeded once");
    assert!(matches!(
        page.rows[0].item.body,
        AgentTimelineItemBodyV1::HistoryBoundary { .. }
    ));
    assert!(matches!(
        &page.rows[2].item.body,
        AgentTimelineItemBodyV1::Message { markdown, .. } if markdown == "history history-assistant"
    ));
    assert_eq!(
        store
            .agent_provider_cursor(&interaction_session_id, &runtime(1))
            .await
            .unwrap()
            .committed_through_sequence,
        0
    );
}

/// A conversation the provider compacted seeds from its summary behind the
/// compaction boundary, which places the transcript records before it. The
/// provider resumes from exactly these rows, so the history is complete:
/// automatic turns, goals and provider recovery stay available. A later
/// runtime continues the timeline after them.
#[tokio::test]
async fn compacted_history_seeds_behind_its_compaction_boundary_as_complete() {
    let temp_dir = TempDir::new().unwrap();
    let mut binding = interaction_binding();
    binding.history_complete = false;
    let store = provision_with_binding(&temp_dir.path().join("domain.sqlite"), binding).await;
    let interaction_session_id = AgentInteractionSessionIdV1::new("interaction-1").unwrap();
    let current = store
        .agent_interaction(&interaction_session_id)
        .await
        .unwrap()
        .unwrap();
    let snapshot = AgentHistorySnapshotV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        binding: current,
        items: vec![
            history_boundary_item(PROVIDER_COMPACTION_HISTORY_BOUNDARY_V1, 4_096),
            history_item(
                "history-summary",
                dure_app::AgentTimelineMessageRoleV1::User,
            ),
            history_item(
                "history-assistant",
                dure_app::AgentTimelineMessageRoleV1::Assistant,
            ),
        ],
        observed_at_ms: 120,
        held_history_end: None,
    };
    assert!(!snapshot.omits_older_history());

    let receipt = store.reconcile_agent_history(&snapshot).await.unwrap();
    assert!(receipt.binding.history_complete);
    assert!(receipt.newly_completed);
    assert!(receipt.timeline_changed);
    assert_eq!(
        store
            .agent_history_hydration_authority(&interaction_session_id)
            .await
            .unwrap()
            .disposition,
        AgentHistoryHydrationDispositionV1::Continuable
    );
    let replay = store.reconcile_agent_history(&snapshot).await.unwrap();
    assert!(!replay.timeline_changed);

    let page = tail(&store).await;
    assert!(page.binding.history_complete);
    assert_eq!(page.rows.len(), 3, "each history row is seeded once");
    assert!(matches!(
        &page.rows[0].item.body,
        AgentTimelineItemBodyV1::HistoryBoundary {
            reason,
            dropped_through_provider_sequence: 4_096,
            ..
        } if reason == PROVIDER_COMPACTION_HISTORY_BOUNDARY_V1
    ));
}

#[tokio::test]
async fn a_history_boundary_can_only_open_a_snapshot() {
    let temp_dir = TempDir::new().unwrap();
    let mut binding = interaction_binding();
    binding.history_complete = false;
    let store = provision_with_binding(&temp_dir.path().join("domain.sqlite"), binding).await;
    let current = store
        .agent_interaction(&AgentInteractionSessionIdV1::new("interaction-1").unwrap())
        .await
        .unwrap()
        .unwrap();
    let error = store
        .reconcile_agent_history(&AgentHistorySnapshotV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            binding: current,
            items: vec![
                history_item("history-user", dure_app::AgentTimelineMessageRoleV1::User),
                history_boundary_item("provider_history_truncated", 1),
            ],
            observed_at_ms: 120,
            held_history_end: None,
        })
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        DomainStoreErrorV1::InvalidRecord { field: "items", .. }
    ));
    assert!(tail(&store).await.rows.is_empty());
}

#[tokio::test]
async fn history_hydration_authority_never_mixes_pre_and_post_commit_rows() {
    let temp_dir = TempDir::new().unwrap();
    let mut binding = interaction_binding();
    binding.history_complete = false;
    let store = provision_with_binding(&temp_dir.path().join("domain.sqlite"), binding).await;
    let interaction_session_id = AgentInteractionSessionIdV1::new("interaction-1").unwrap();
    let stale = store
        .agent_interaction(&interaction_session_id)
        .await
        .unwrap()
        .unwrap();
    let snapshot = AgentHistorySnapshotV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        binding: stale,
        items: vec![history_item(
            "history-atomic-snapshot",
            dure_app::AgentTimelineMessageRoleV1::Assistant,
        )],
        observed_at_ms: 120,
        held_history_end: None,
    };

    let mut reader = store.pool.acquire().await.unwrap();
    sqlx::query("BEGIN DEFERRED")
        .execute(&mut *reader)
        .await
        .unwrap();
    assert!(!sqlx::query_scalar::<_, bool>(
        "SELECT history_complete FROM agent_interaction_sessions WHERE interaction_session_id = ?1",
    )
    .bind(interaction_session_id.as_str())
    .fetch_one(&mut *reader)
    .await
    .unwrap());

    let committed = store.reconcile_agent_history(&snapshot).await.unwrap();
    assert!(committed.binding.history_complete);
    let pre_commit =
        super::agent_timeline::history_hydration_authority_on(&mut reader, &interaction_session_id)
            .await
            .unwrap();
    assert!(!pre_commit.binding.history_complete);
    assert_eq!(
        pre_commit.disposition,
        AgentHistoryHydrationDispositionV1::Seedable
    );
    sqlx::query("COMMIT").execute(&mut *reader).await.unwrap();

    let post_commit = store
        .agent_history_hydration_authority(&interaction_session_id)
        .await
        .unwrap();
    assert!(post_commit.binding.history_complete);
    assert_eq!(
        post_commit.disposition,
        AgentHistoryHydrationDispositionV1::Continuable
    );
    assert!(
        !store
            .reconcile_agent_history(&snapshot)
            .await
            .unwrap()
            .newly_completed
    );
}

#[tokio::test]
async fn incomplete_history_without_a_provider_conversation_fails_closed() {
    let temp_dir = TempDir::new().unwrap();
    let mut binding = interaction_binding();
    binding.provider_conversation_ref = None;
    binding.history_complete = false;
    let store = provision_with_binding(&temp_dir.path().join("domain.sqlite"), binding).await;
    assert!(matches!(
        store
            .agent_history_hydration_authority(
                &AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
            )
            .await
            .unwrap_err(),
        DomainStoreErrorV1::IdentityConflict { .. }
    ));
}

/// Live content after an unavailable provider snapshot is never preceded by
/// older history; a later runtime continues the timeline after it.
#[tokio::test]
async fn incomplete_history_with_live_content_is_continued_not_seeded() {
    let temp_dir = TempDir::new().unwrap();
    let mut binding = interaction_binding();
    binding.history_complete = false;
    let store = provision_with_binding(&temp_dir.path().join("domain.sqlite"), binding).await;
    store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![AgentTimelineMutationV1::Append {
                item: AgentTimelineItemDraftV1 {
                    item_id: AgentTimelineItemIdV1::new("live-message").unwrap(),
                    turn_id: None,
                    client_message_id: None,
                    provider_message_id: None,
                    body: AgentTimelineItemBodyV1::Message {
                        role: dure_app::AgentTimelineMessageRoleV1::Assistant,
                        markdown: "live content after unavailable history".into(),
                    },
                    created_at_ms: 110,
                },
            }],
        ))
        .await
        .unwrap();

    let authority = store
        .agent_history_hydration_authority(
            &AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        authority.disposition,
        AgentHistoryHydrationDispositionV1::Continuable
    );
    assert!(!authority.binding.history_complete);
}

#[tokio::test]
async fn history_reconciliation_rejects_failure_lifecycle_and_pending_authority() {
    let temp_dir = TempDir::new().unwrap();
    let mut binding = interaction_binding();
    binding.history_complete = false;
    let failure_store =
        provision_with_binding(&temp_dir.path().join("failure.sqlite"), binding).await;
    failure_store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![AgentTimelineMutationV1::Append {
                item: AgentTimelineItemDraftV1 {
                    item_id: AgentTimelineItemIdV1::new("visible-failure").unwrap(),
                    turn_id: None,
                    client_message_id: None,
                    provider_message_id: None,
                    body: AgentTimelineItemBodyV1::Lifecycle {
                        state: dure_app::AgentTimelineLifecycleStateV1::TurnFailed,
                        detail: None,
                    },
                    created_at_ms: 110,
                },
            }],
        ))
        .await
        .unwrap();
    let current = failure_store
        .agent_interaction(&AgentInteractionSessionIdV1::new("interaction-1").unwrap())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        failure_store
            .reconcile_agent_history(&AgentHistorySnapshotV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                binding: current,
                items: vec![history_item(
                    "history-after-failure",
                    dure_app::AgentTimelineMessageRoleV1::Assistant,
                )],
                observed_at_ms: 120,
                held_history_end: None,
            })
            .await
            .unwrap_err(),
        DomainStoreErrorV1::IdentityConflict { .. }
    ));

    let mut binding = interaction_binding();
    binding.history_complete = false;
    let abnormal_store =
        provision_with_binding(&temp_dir.path().join("abnormal.sqlite"), binding).await;
    abnormal_store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![AgentTimelineMutationV1::Append {
                item: AgentTimelineItemDraftV1 {
                    item_id: AgentTimelineItemIdV1::new("abnormal-exit").unwrap(),
                    turn_id: None,
                    client_message_id: None,
                    provider_message_id: None,
                    body: AgentTimelineItemBodyV1::Lifecycle {
                        state: dure_app::AgentTimelineLifecycleStateV1::SessionExited,
                        detail: Some("provider exited unexpectedly".into()),
                    },
                    created_at_ms: 110,
                },
            }],
        ))
        .await
        .unwrap();
    let current = abnormal_store
        .agent_interaction(&AgentInteractionSessionIdV1::new("interaction-1").unwrap())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        abnormal_store
            .reconcile_agent_history(&AgentHistorySnapshotV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                binding: current,
                items: vec![history_item(
                    "history-after-abnormal-exit",
                    dure_app::AgentTimelineMessageRoleV1::Assistant,
                )],
                observed_at_ms: 120,
                held_history_end: None,
            })
            .await
            .unwrap_err(),
        DomainStoreErrorV1::IdentityConflict { .. }
    ));

    let mut binding = interaction_binding();
    binding.history_complete = false;
    let pending_store =
        provision_with_binding(&temp_dir.path().join("pending.sqlite"), binding).await;
    pending_store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![AgentTimelineMutationV1::PutPending {
                request: pending_request(),
            }],
        ))
        .await
        .unwrap();
    let current = pending_store
        .agent_interaction(&AgentInteractionSessionIdV1::new("interaction-1").unwrap())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        pending_store
            .reconcile_agent_history(&AgentHistorySnapshotV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                binding: current,
                items: vec![history_item(
                    "history-during-pending",
                    dure_app::AgentTimelineMessageRoleV1::Assistant,
                )],
                observed_at_ms: 120,
                held_history_end: None,
            })
            .await
            .unwrap_err(),
        DomainStoreErrorV1::IdentityConflict { .. }
    ));
}

#[tokio::test]
async fn history_reconciliation_rejects_visible_content_and_rolls_back_item_conflicts() {
    let temp_dir = TempDir::new().unwrap();
    let mut binding = interaction_binding();
    binding.history_complete = false;
    let store = provision_with_binding(&temp_dir.path().join("domain.sqlite"), binding).await;
    store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![AgentTimelineMutationV1::Append {
                item: AgentTimelineItemDraftV1 {
                    item_id: AgentTimelineItemIdV1::new("existing-message").unwrap(),
                    turn_id: None,
                    client_message_id: None,
                    provider_message_id: None,
                    body: AgentTimelineItemBodyV1::Message {
                        role: dure_app::AgentTimelineMessageRoleV1::Assistant,
                        markdown: "live content".into(),
                    },
                    created_at_ms: 110,
                },
            }],
        ))
        .await
        .unwrap();
    let current = store
        .agent_interaction(&AgentInteractionSessionIdV1::new("interaction-1").unwrap())
        .await
        .unwrap()
        .unwrap();
    let error = store
        .reconcile_agent_history(&AgentHistorySnapshotV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            binding: current,
            items: vec![history_item(
                "history-user",
                dure_app::AgentTimelineMessageRoleV1::User,
            )],
            observed_at_ms: 120,
            held_history_end: None,
        })
        .await
        .unwrap_err();
    assert!(matches!(error, DomainStoreErrorV1::IdentityConflict { .. }));
    let page = tail(&store).await;
    assert!(!page.binding.history_complete);
    assert_eq!(page.rows.len(), 1);

    let mut binding = interaction_binding();
    binding.history_complete = false;
    let conflict_store =
        provision_with_binding(&temp_dir.path().join("conflict.sqlite"), binding).await;
    conflict_store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![AgentTimelineMutationV1::Append {
                item: AgentTimelineItemDraftV1 {
                    item_id: AgentTimelineItemIdV1::new("history-collision").unwrap(),
                    turn_id: None,
                    client_message_id: None,
                    provider_message_id: None,
                    body: AgentTimelineItemBodyV1::ProviderEvidence {
                        namespace: "provider.fake".into(),
                        kind: "hidden".into(),
                        value: json!({}),
                    },
                    created_at_ms: 110,
                },
            }],
        ))
        .await
        .unwrap();
    let current = conflict_store
        .agent_interaction(&AgentInteractionSessionIdV1::new("interaction-1").unwrap())
        .await
        .unwrap()
        .unwrap();
    let conflict = AgentHistorySnapshotV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        binding: current,
        items: vec![
            history_item(
                "history-would-be-partial",
                dure_app::AgentTimelineMessageRoleV1::User,
            ),
            history_item(
                "history-collision",
                dure_app::AgentTimelineMessageRoleV1::Assistant,
            ),
        ],
        observed_at_ms: 120,
        held_history_end: None,
    };
    assert!(matches!(
        conflict_store
            .reconcile_agent_history(&conflict)
            .await
            .unwrap_err(),
        DomainStoreErrorV1::IdentityConflict { .. }
    ));
    let page = tail(&conflict_store).await;
    assert!(!page.binding.history_complete);
    assert_eq!(page.rows.len(), 1);
}

#[tokio::test]
async fn before_pages_advance_from_the_oldest_returned_row_without_overlap() {
    let temp_dir = TempDir::new().unwrap();
    let store = provision(&temp_dir.path().join("domain.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    for sequence in 1..=4 {
        store
            .apply_agent_provider_event(&provider_event(
                sequence,
                vec![AgentTimelineMutationV1::Append {
                    item: AgentTimelineItemDraftV1 {
                        item_id: AgentTimelineItemIdV1::new(format!("provider-item-{sequence}"))
                            .unwrap(),
                        turn_id: None,
                        client_message_id: None,
                        provider_message_id: None,
                        body: AgentTimelineItemBodyV1::ProviderEvidence {
                            namespace: "provider.fake".into(),
                            kind: "page_item".into(),
                            value: json!({ "sequence": sequence }),
                        },
                        created_at_ms: 200 + sequence,
                    },
                }],
            ))
            .await
            .unwrap();
    }

    let tail = read_page(&store, AgentTimelineReadDirectionV1::Tail, None, 2).await;
    assert_eq!(
        tail.rows
            .iter()
            .map(|row| row.cursor.sequence)
            .collect::<Vec<_>>(),
        vec![5, 6]
    );
    let older = read_page(
        &store,
        AgentTimelineReadDirectionV1::Before,
        Some(tail.rows[0].cursor.clone()),
        2,
    )
    .await;
    assert_eq!(
        older
            .rows
            .iter()
            .map(|row| row.cursor.sequence)
            .collect::<Vec<_>>(),
        vec![3, 4]
    );
    assert_eq!(older.final_cursor.sequence, 3);
    let oldest = read_page(
        &store,
        AgentTimelineReadDirectionV1::Before,
        Some(older.final_cursor),
        2,
    )
    .await;
    assert_eq!(
        oldest
            .rows
            .iter()
            .map(|row| row.cursor.sequence)
            .collect::<Vec<_>>(),
        vec![1, 2]
    );
}

#[tokio::test]
async fn timeline_reads_bound_live_heads_and_pending_requests_outside_the_row_page() {
    let temp_dir = TempDir::new().unwrap();
    let store = provision(&temp_dir.path().join("domain.sqlite")).await;
    let pending = (0..MAX_AGENT_PENDING_REQUESTS_V1)
        .map(|index| AgentTimelineMutationV1::PutPending {
            request: AgentPendingRequestDraftV1 {
                request_id: AgentInteractionRequestIdV1::new(format!("permission-{index}"))
                    .unwrap(),
                kind: AgentPendingRequestKindV1::Permission,
                turn_id: None,
                client_message_id: AgentClientMessageIdV1::new(format!("client-{index}")).unwrap(),
                payload: json!({ "index": index }),
                created_at_ms: 300 + i64::try_from(index).unwrap(),
            },
        })
        .collect();
    store
        .apply_agent_provider_event(&provider_event(1, pending))
        .await
        .unwrap();
    let live_heads = (0..MAX_AGENT_TIMELINE_LIVE_TEXT_HEADS_V1)
        .map(|index| AgentTimelineMutationV1::AppendText {
            fragment: AgentTimelineTextFragmentV1 {
                stream_id: AgentTimelineStreamIdV1::new(format!("stream-{index}")).unwrap(),
                item_id: AgentTimelineItemIdV1::new(format!("live-item-{index}")).unwrap(),
                kind: AgentTimelineTextKindV1::Assistant,
                fragment: "x".into(),
                turn_id: None,
                client_message_id: None,
                provider_message_id: AgentProviderMessageIdV1::new(format!("message-{index}"))
                    .unwrap(),
                observed_at_ms: 400 + i64::try_from(index).unwrap(),
            },
        })
        .collect();
    store
        .apply_agent_provider_event(&provider_event(2, live_heads))
        .await
        .unwrap();
    let page = tail(&store).await;
    assert_eq!(page.pending_requests.len(), MAX_AGENT_PENDING_REQUESTS_V1);
    assert_eq!(page.live_text.len(), MAX_AGENT_TIMELINE_LIVE_TEXT_HEADS_V1);

    let extra_pending = provider_event(
        3,
        vec![AgentTimelineMutationV1::PutPending {
            request: AgentPendingRequestDraftV1 {
                request_id: AgentInteractionRequestIdV1::new("permission-overflow").unwrap(),
                kind: AgentPendingRequestKindV1::Permission,
                turn_id: None,
                client_message_id: AgentClientMessageIdV1::new("client-overflow").unwrap(),
                payload: json!({}),
                created_at_ms: 500,
            },
        }],
    );
    assert!(matches!(
        store
            .apply_agent_provider_event(&extra_pending)
            .await
            .unwrap_err(),
        DomainStoreErrorV1::InvalidRecord { .. }
    ));
    let extra_live = provider_event(
        3,
        vec![AgentTimelineMutationV1::AppendText {
            fragment: AgentTimelineTextFragmentV1 {
                stream_id: AgentTimelineStreamIdV1::new("stream-overflow").unwrap(),
                item_id: AgentTimelineItemIdV1::new("live-item-overflow").unwrap(),
                kind: AgentTimelineTextKindV1::Assistant,
                fragment: "x".into(),
                turn_id: None,
                client_message_id: None,
                provider_message_id: AgentProviderMessageIdV1::new("message-overflow").unwrap(),
                observed_at_ms: 501,
            },
        }],
    );
    assert!(matches!(
        store
            .apply_agent_provider_event(&extra_live)
            .await
            .unwrap_err(),
        DomainStoreErrorV1::InvalidRecord { .. }
    ));
}

#[tokio::test]
async fn answer_completion_and_the_matching_provider_resolution_converge_once() {
    let temp_dir = TempDir::new().unwrap();
    let store = provision(&temp_dir.path().join("domain.sqlite")).await;
    store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![AgentTimelineMutationV1::PutPending {
                request: pending_request(),
            }],
        ))
        .await
        .unwrap();
    let intent = AgentPendingAnswerIntentV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
        runtime: runtime(1),
        request_id: AgentInteractionRequestIdV1::new("permission-1").unwrap(),
        client_message_id: AgentClientMessageIdV1::new("client-message-1").unwrap(),
        idempotency_key: "answer-success-1".into(),
        answer: json!({ "decision": "allow" }),
        requested_at_ms: 130,
    };
    assert!(
        store
            .prepare_agent_pending_answer(&intent)
            .await
            .unwrap()
            .newly_prepared
    );
    let mut retried_intent = intent.clone();
    retried_intent.requested_at_ms = 999;
    let retry = store
        .prepare_agent_pending_answer(&retried_intent)
        .await
        .unwrap();
    assert!(!retry.newly_prepared);
    assert_eq!(retry.intent.requested_at_ms, 130);
    let provider_receipt = json!({
        "clientMessageId": "client-message-1",
        "kind": "permission",
        "outcome": "allow",
        "requestId": "permission-1"
    });
    let completion = AgentCompletePendingAnswerV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        idempotency_key: intent.idempotency_key.clone(),
        state: AgentPendingAnswerStateV1::Succeeded,
        provider_receipt: Some(provider_receipt.clone()),
        updated_at_ms: 131,
    };
    assert_eq!(
        store
            .complete_agent_pending_answer(&completion)
            .await
            .unwrap()
            .state,
        AgentPendingAnswerStateV1::Succeeded
    );
    assert!(tail(&store).await.pending_requests.is_empty());
    let resolution = store
        .apply_agent_provider_event(&provider_event(
            2,
            vec![AgentTimelineMutationV1::ResolvePending {
                request_id: AgentInteractionRequestIdV1::new("permission-1").unwrap(),
                outcome: provider_receipt,
                resolved_at_ms: 132,
            }],
        ))
        .await
        .unwrap();
    assert!(!resolution.pending_changed);
    assert_eq!(
        store
            .complete_agent_pending_answer(&completion)
            .await
            .unwrap()
            .state,
        AgentPendingAnswerStateV1::Succeeded
    );
    let page = tail(&store).await;
    let answers: Vec<_> = page
        .rows
        .iter()
        .map(|row| serde_json::to_value(&row.item.body).unwrap())
        .filter(|body| body["type"] == "pending_answer")
        .collect();
    assert_eq!(
        answers.len(),
        1,
        "a confirmed answer must remain in the shared timeline exactly once"
    );
    assert_eq!(answers[0]["answer"], intent.answer);
    assert_eq!(
        answers[0]["request"]["request"]["requestId"],
        "permission-1"
    );
}

#[tokio::test]
async fn confirmed_answer_history_preserves_payload_bounds_across_reopen() {
    let temp_dir = TempDir::new().unwrap();
    let path = temp_dir.path().join("domain.sqlite");
    let store = provision(&path).await;
    let mut request = pending_request();
    request.payload = json!({ "context": "x".repeat(80_000) });
    store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![AgentTimelineMutationV1::PutPending {
                request: request.clone(),
            }],
        ))
        .await
        .unwrap();
    let mut intent = pending_answer_intent("permission-1", "large-answer", 130);
    intent.answer = json!({ "response": "y".repeat(80_000) });
    store.prepare_agent_pending_answer(&intent).await.unwrap();
    store
        .complete_agent_pending_answer(&AgentCompletePendingAnswerV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            idempotency_key: intent.idempotency_key.clone(),
            state: AgentPendingAnswerStateV1::Succeeded,
            provider_receipt: Some(json!({ "delivered": true })),
            updated_at_ms: 131,
        })
        .await
        .unwrap();
    drop(store);
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let page = tail(&store).await;
    let AgentTimelineItemBodyV1::PendingAnswer {
        request: retained,
        answer,
        ..
    } = &page.rows.last().unwrap().item.body
    else {
        panic!("confirmed answer missing");
    };
    assert_eq!(retained.request, request);
    assert_eq!(*answer, intent.answer);
    assert!(page.pending_requests.is_empty());
}

#[tokio::test]
async fn authoritative_snapshot_marks_a_prepared_pending_answer_uncertain() {
    let temp_dir = TempDir::new().unwrap();
    let store = provision(&temp_dir.path().join("domain.sqlite")).await;
    store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![
                AgentTimelineMutationV1::PutPending {
                    request: pending_request(),
                },
                AgentTimelineMutationV1::PutPending {
                    request: pending_request_with_id("permission-retained"),
                },
            ],
        ))
        .await
        .unwrap();
    let intent = pending_answer_intent("permission-1", "answer-uncertain-1", 130);
    let retained = pending_answer_intent("permission-retained", "answer-retained-1", 131);
    store.prepare_agent_pending_answer(&intent).await.unwrap();
    store.prepare_agent_pending_answer(&retained).await.unwrap();

    store
        .reconcile_agent_pending_snapshot(&AgentPendingSnapshotV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
            runtime: runtime(1),
            observed_through_sequence: 1,
            requests: vec![pending_request_with_id("permission-retained")],
            observed_at_ms: 140,
        })
        .await
        .unwrap();

    let page = tail(&store).await;
    assert_eq!(page.pending_requests.len(), 1);
    assert_eq!(
        page.pending_requests[0].request.request_id.as_str(),
        "permission-retained"
    );
    let receipt = store.prepare_agent_pending_answer(&intent).await.unwrap();
    assert!(!receipt.newly_prepared);
    assert_eq!(receipt.state, AgentPendingAnswerStateV1::Uncertain);
    assert_eq!(receipt.provider_receipt, None);
    assert_eq!(receipt.updated_at_ms, 140);
    assert_eq!(
        store
            .prepare_agent_pending_answer(&retained)
            .await
            .unwrap()
            .state,
        AgentPendingAnswerStateV1::Prepared
    );
    assert!(matches!(
        store
            .complete_agent_pending_answer(&AgentCompletePendingAnswerV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                idempotency_key: intent.idempotency_key,
                state: AgentPendingAnswerStateV1::Uncertain,
                provider_receipt: None,
                updated_at_ms: 141,
            })
            .await
            .unwrap_err(),
        DomainStoreErrorV1::InvalidRecord { .. }
    ));
}

#[tokio::test]
async fn runtime_replacement_marks_only_prepared_pending_answers_uncertain() {
    let temp_dir = TempDir::new().unwrap();
    let store = provision(&temp_dir.path().join("domain.sqlite")).await;
    store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![
                AgentTimelineMutationV1::PutPending {
                    request: pending_request_with_id("permission-prepared"),
                },
                AgentTimelineMutationV1::PutPending {
                    request: pending_request_with_id("permission-succeeded"),
                },
                AgentTimelineMutationV1::PutPending {
                    request: pending_request_with_id("permission-failed"),
                },
            ],
        ))
        .await
        .unwrap();
    let prepared = pending_answer_intent("permission-prepared", "answer-runtime-prepared", 130);
    let succeeded = pending_answer_intent("permission-succeeded", "answer-runtime-succeeded", 131);
    let failed = pending_answer_intent("permission-failed", "answer-runtime-failed", 132);
    for intent in [&prepared, &succeeded, &failed] {
        store.prepare_agent_pending_answer(intent).await.unwrap();
    }
    store
        .complete_agent_pending_answer(&AgentCompletePendingAnswerV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            idempotency_key: succeeded.idempotency_key.clone(),
            state: AgentPendingAnswerStateV1::Succeeded,
            provider_receipt: Some(json!({ "delivered": true })),
            updated_at_ms: 133,
        })
        .await
        .unwrap();
    store
        .complete_agent_pending_answer(&AgentCompletePendingAnswerV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            idempotency_key: failed.idempotency_key.clone(),
            state: AgentPendingAnswerStateV1::Failed,
            provider_receipt: Some(json!({ "errorCode": "provider_failed" })),
            updated_at_ms: 134,
        })
        .await
        .unwrap();

    store
        .replace_agent_interaction_runtime(&AgentRuntimeReplacementV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
            expected_binding_revision: 1,
            source: runtime(1),
            source_execution_profile: interaction_binding().execution_profile,
            target: runtime(2),
            target_execution_profile: AgentExecutionProfileV1::ProviderDefault,
            provider_conversation_ref: Some("conversation-1".into()),
            replaced_at_ms: 140,
            target_provider_id: None,
        })
        .await
        .unwrap();

    assert!(tail(&store).await.pending_requests.is_empty());
    for (intent, expected) in [
        (&prepared, AgentPendingAnswerStateV1::Uncertain),
        (&succeeded, AgentPendingAnswerStateV1::Succeeded),
        (&failed, AgentPendingAnswerStateV1::Failed),
    ] {
        let receipt = store.prepare_agent_pending_answer(intent).await.unwrap();
        assert!(!receipt.newly_prepared);
        assert_eq!(receipt.state, expected);
    }
    let confirmed: Vec<_> = tail(&store)
        .await
        .rows
        .into_iter()
        .filter_map(|row| match row.item.body {
            AgentTimelineItemBodyV1::PendingAnswer { request, .. } => Some(request),
            _ => None,
        })
        .collect();
    assert_eq!(
        confirmed.len(),
        1,
        "failed and uncertain answers do not become successful history"
    );
    assert_eq!(
        confirmed[0].request.request_id.as_str(),
        "permission-succeeded"
    );
    assert_eq!(confirmed[0].runtime, runtime(1));
    assert_eq!(
        store
            .complete_agent_pending_answer(&AgentCompletePendingAnswerV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                idempotency_key: succeeded.idempotency_key,
                state: AgentPendingAnswerStateV1::Succeeded,
                provider_receipt: Some(json!({ "delivered": true })),
                updated_at_ms: 141,
            })
            .await
            .unwrap()
            .state,
        AgentPendingAnswerStateV1::Succeeded
    );
}

#[tokio::test]
async fn schema_27_migrates_pending_answer_effects_without_losing_prepared_rows() {
    let temp_dir = TempDir::new().unwrap();
    let path = temp_dir.path().join("domain.sqlite");
    let store = provision(&path).await;
    store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![AgentTimelineMutationV1::PutPending {
                request: pending_request(),
            }],
        ))
        .await
        .unwrap();
    let intent = pending_answer_intent("permission-1", "answer-migrated-1", 130);
    store.prepare_agent_pending_answer(&intent).await.unwrap();
    store.close().await;

    let mut connection = SqliteConnection::connect_with(&writable_connect_options(&path))
        .await
        .unwrap();
    downgrade_workflow_launch_fixture_to_v31(&mut connection)
        .await
        .unwrap();
    crate::migration_test_support::remove_post_v32_dispatch_stop_storage(&mut connection).await;
    sqlx::query(
        "UPDATE store_metadata SET schema_version = 27, min_reader_version = 27, min_writer_version = 27 WHERE singleton = 1",
    )
    .execute(&mut connection)
    .await
    .unwrap();
    connection.close().await.unwrap();

    let migrated = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        migrated.schema_info().schema_version,
        dure_app::CURRENT_STORE_SCHEMA_VERSION
    );
    migrated
        .reconcile_agent_pending_snapshot(&AgentPendingSnapshotV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
            runtime: runtime(1),
            observed_through_sequence: 1,
            requests: vec![],
            observed_at_ms: 140,
        })
        .await
        .unwrap();
    assert_eq!(
        migrated
            .prepare_agent_pending_answer(&intent)
            .await
            .unwrap()
            .state,
        AgentPendingAnswerStateV1::Uncertain
    );
}

#[tokio::test]
async fn schema_22_migrates_additively_to_the_timeline_authority() {
    let temp_dir = TempDir::new().unwrap();
    let path = temp_dir.path().join("domain.sqlite");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    store.close().await;
    let mut connection = SqliteConnection::connect_with(&writable_connect_options(&path))
        .await
        .unwrap();
    for table in [
        "agent_pending_answer_effects",
        "agent_turn_effects",
        "agent_pending_requests",
        "agent_provider_gaps",
        "agent_timeline_source_receipts",
        "agent_timeline_live_text",
        "agent_timeline_rows",
        "agent_provider_streams",
        "agent_interaction_sessions",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(format!("DROP TABLE {table}")))
            .execute(&mut connection)
            .await
            .unwrap();
    }
    downgrade_workflow_launch_fixture_to_v31(&mut connection)
        .await
        .unwrap();
    crate::migration_test_support::remove_post_v32_dispatch_stop_storage(&mut connection).await;
    sqlx::query(
        "UPDATE store_metadata SET schema_version = 22, min_reader_version = 1, min_writer_version = 1 WHERE singleton = 1",
    )
    .execute(&mut connection)
    .await
    .unwrap();
    connection.close().await.unwrap();

    let migrated = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        migrated.schema_info().schema_version,
        dure_app::CURRENT_STORE_SCHEMA_VERSION
    );
    let tables = sqlx::query_scalar::<_, String>(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'agent_timeline_rows'",
    )
    .fetch_all(&migrated.pool)
    .await
    .unwrap();
    assert_eq!(tables, vec!["agent_timeline_rows"]);
}

#[tokio::test]
async fn concurrent_clients_cannot_replace_the_active_turn() {
    let temp_dir = TempDir::new().unwrap();
    let path = temp_dir.path().join("domain.sqlite");
    let first_client = provision(&path).await;
    let second_client = SqliteDomainStore::open(&path).await.unwrap();
    let first = start_turn();
    let mut second = first.clone();
    second.turn_id = AgentTurnIdV1::new("turn-2").unwrap();
    second.client_message_id = AgentClientMessageIdV1::new("client-message-2").unwrap();
    second.input = "Another teammate's request".into();
    let (left, right) = tokio::join!(
        first_client.record_agent_turn_intent(&first, None),
        second_client.record_agent_turn_intent(&second, None),
    );
    assert_eq!(usize::from(left.is_ok()) + usize::from(right.is_ok()), 1);
    let (winner, loser, failure) = match left {
        Ok(_) => (&first, &second, right.unwrap_err()),
        Err(failure) => (&second, &first, failure),
    };
    assert!(matches!(
        failure,
        DomainStoreErrorV1::IdentityConflict { .. }
    ));
    let page = tail(&first_client).await;
    assert_eq!(page.rows.len(), 2);
    assert_eq!(page.active_turn.as_ref().unwrap().turn_id, winner.turn_id);
    assert_eq!(
        first_client
            .record_agent_turn_intent(winner, None)
            .await
            .unwrap()
            .state,
        AgentTurnEffectStateV1::Uncertain,
    );
    first_client
        .apply_agent_provider_event(&provider_event(
            1,
            vec![AgentTimelineMutationV1::Append {
                item: AgentTimelineItemDraftV1 {
                    item_id: AgentTimelineItemIdV1::new("winner-completed").unwrap(),
                    turn_id: Some(winner.turn_id.clone()),
                    client_message_id: Some(winner.client_message_id.clone()),
                    provider_message_id: None,
                    body: AgentTimelineItemBodyV1::Lifecycle {
                        state: AgentTimelineLifecycleStateV1::TurnCompleted,
                        detail: None,
                    },
                    created_at_ms: 120,
                },
            }],
        ))
        .await
        .unwrap();
    assert!(
        second_client
            .record_agent_turn_intent(loser, None)
            .await
            .unwrap()
            .newly_prepared
    );
    assert_eq!(
        tail(&first_client).await.active_turn.unwrap().turn_id,
        loser.turn_id
    );
}

#[tokio::test]
async fn idle_conversation_cannot_record_a_steer() {
    let temp_dir = TempDir::new().unwrap();
    let store = provision(&temp_dir.path().join("domain.sqlite")).await;
    assert!(matches!(
        store.record_agent_steer_intent(&start_turn(), None).await,
        Err(DomainStoreErrorV1::IdentityConflict { .. }),
    ));
    assert!(tail(&store).await.rows.is_empty());
}

#[tokio::test]
async fn steer_cannot_record_input_for_another_active_turn() {
    let temp_dir = TempDir::new().unwrap();
    let store = provision(&temp_dir.path().join("domain.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let mut stale = start_turn();
    stale.turn_id = AgentTurnIdV1::new("stale-turn").unwrap();
    stale.client_message_id = AgentClientMessageIdV1::new("stale-steer").unwrap();
    assert!(matches!(
        store.record_agent_steer_intent(&stale, None).await,
        Err(DomainStoreErrorV1::IdentityConflict { .. }),
    ));
    let page = tail(&store).await;
    assert_eq!(page.rows.len(), 2);
    assert_eq!(page.active_turn.unwrap().turn_id, start_turn().turn_id);
}

#[tokio::test]
async fn steer_intent_appends_one_user_row_under_the_running_turn() {
    let temp_dir = TempDir::new().unwrap();
    let store = provision(&temp_dir.path().join("domain.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let baseline = tail(&store).await;
    let lifecycle_rows = |page: &dure_app::AgentTimelinePageV1| {
        page.rows
            .iter()
            .filter(|row| matches!(row.item.body, AgentTimelineItemBodyV1::Lifecycle { .. }))
            .count()
    };

    let mut steer = start_turn();
    steer.client_message_id = AgentClientMessageIdV1::new("client-steer-1").unwrap();
    steer.input = "also cover the tests".into();
    steer.requested_at_ms = 150;
    let receipt = store.record_agent_steer_intent(&steer, None).await.unwrap();
    assert!(receipt.newly_prepared);
    assert_eq!(receipt.state, AgentTurnEffectStateV1::Prepared);

    let after = tail(&store).await;
    assert_eq!(after.rows.len(), baseline.rows.len() + 1);
    assert_eq!(lifecycle_rows(&after), lifecycle_rows(&baseline));
    let row = after.rows.last().unwrap();
    assert_eq!(
        row.item.turn_id,
        Some(AgentTurnIdV1::new("turn-1").unwrap())
    );
    assert_eq!(
        row.item.client_message_id,
        Some(AgentClientMessageIdV1::new("client-steer-1").unwrap())
    );
    assert_eq!(
        row.item.body,
        AgentTimelineItemBodyV1::Message {
            role: dure_app::AgentTimelineMessageRoleV1::User,
            markdown: "also cover the tests".into(),
        }
    );

    let mut replay = steer.clone();
    replay.requested_at_ms = 999;
    let retry = store
        .record_agent_steer_intent(&replay, None)
        .await
        .unwrap();
    assert!(!retry.newly_prepared);
    assert_eq!(retry.state, AgentTurnEffectStateV1::Uncertain);
    assert_eq!(retry.intent.requested_at_ms, 150);
    assert_eq!(tail(&store).await.rows.len(), baseline.rows.len() + 1);

    let mut conflicting = steer.clone();
    conflicting.input = "a different steer body".into();
    assert!(matches!(
        store.record_agent_steer_intent(&conflicting, None).await,
        Err(DomainStoreErrorV1::IdempotencyConflict { .. })
    ));

    store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![session_lifecycle(
                "provider-exited",
                AgentTimelineLifecycleStateV1::SessionExited,
                200,
            )],
        ))
        .await
        .unwrap();
    let settled = tail(&store).await;
    assert!(settled.active_turn.is_none());
    let receipt = store
        .record_agent_steer_intent(&replay, None)
        .await
        .unwrap();
    assert!(!receipt.newly_prepared);
    assert_eq!(receipt.intent, steer);
    let mut late = steer.clone();
    late.client_message_id = AgentClientMessageIdV1::new("late-steer").unwrap();
    assert!(matches!(
        store.record_agent_steer_intent(&late, None).await,
        Err(DomainStoreErrorV1::IdentityConflict { .. }),
    ));
    assert_eq!(tail(&store).await.rows, settled.rows);
}

#[tokio::test]
async fn runtime_replacement_converges_open_turns_with_a_terminal_row() {
    let temp_dir = TempDir::new().unwrap();
    let store = provision(&temp_dir.path().join("domain.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let before = tail(&store).await;

    let replacement_request = AgentRuntimeReplacementV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
        expected_binding_revision: 1,
        source: runtime(1),
        source_execution_profile: interaction_binding().execution_profile,
        target: runtime(2),
        target_execution_profile: AgentExecutionProfileV1::ProviderDefault,
        provider_conversation_ref: Some("conversation-1".into()),
        replaced_at_ms: 140,
        target_provider_id: None,
    };
    store
        .replace_agent_interaction_runtime(&replacement_request)
        .await
        .unwrap();

    // The replacement is the durable proof the open turn can never finish:
    // it must append that turn's terminal row itself.
    let after = tail(&store).await;
    assert_eq!(after.rows.len(), before.rows.len() + 1);
    let row = after.rows.last().unwrap();
    assert_eq!(
        row.item.client_message_id,
        Some(AgentClientMessageIdV1::new("client-message-1").unwrap())
    );
    assert_eq!(
        row.item.turn_id,
        Some(AgentTurnIdV1::new("turn-1").unwrap())
    );
    assert_eq!(row.item.created_at_ms, 140);
    assert_eq!(
        row.item.body,
        AgentTimelineItemBodyV1::Lifecycle {
            state: dure_app::AgentTimelineLifecycleStateV1::TurnFailed,
            detail: Some("runtime_replaced".into()),
        }
    );

    let mut retried = replacement_request;
    retried.replaced_at_ms = 999;
    store
        .replace_agent_interaction_runtime(&retried)
        .await
        .unwrap();
    assert_eq!(tail(&store).await.rows.len(), before.rows.len() + 1);
}

#[tokio::test]
async fn runtime_replacement_leaves_finished_turns_alone() {
    let temp_dir = TempDir::new().unwrap();
    let store = provision(&temp_dir.path().join("domain.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![AgentTimelineMutationV1::Append {
                item: AgentTimelineItemDraftV1 {
                    item_id: AgentTimelineItemIdV1::new("terminal-1").unwrap(),
                    turn_id: None,
                    client_message_id: Some(
                        AgentClientMessageIdV1::new("client-message-1").unwrap(),
                    ),
                    provider_message_id: None,
                    body: AgentTimelineItemBodyV1::Lifecycle {
                        state: dure_app::AgentTimelineLifecycleStateV1::TurnCompleted,
                        detail: None,
                    },
                    created_at_ms: 130,
                },
            }],
        ))
        .await
        .unwrap();
    let before = tail(&store).await;

    store
        .replace_agent_interaction_runtime(&AgentRuntimeReplacementV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
            expected_binding_revision: 1,
            source: runtime(1),
            source_execution_profile: interaction_binding().execution_profile,
            target: runtime(2),
            target_execution_profile: AgentExecutionProfileV1::ProviderDefault,
            provider_conversation_ref: Some("conversation-1".into()),
            replaced_at_ms: 140,
            target_provider_id: None,
        })
        .await
        .unwrap();
    assert_eq!(tail(&store).await.rows.len(), before.rows.len());
}

#[tokio::test]
async fn bindings_page_in_order_and_the_newest_finished_turn_is_found_behind_later_rows() {
    let directory = TempDir::new().unwrap();
    let store = provision(&directory.path().join("dure.sqlite")).await;
    let first = interaction_binding();
    store
        .upsert_agent(&AgentRecordV1 {
            agent_id: AgentIdV1::new("agent-2").unwrap(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: ProviderIdV1::new("provider.fake").unwrap(),
            display_name: "Second".into(),
            created_at_ms: 3,
            updated_at_ms: 3,
        })
        .await
        .unwrap();
    let second = AgentInteractionBindingV1 {
        interaction_session_id: AgentInteractionSessionIdV1::new("interaction-2").unwrap(),
        agent_id: AgentIdV1::new("agent-2").unwrap(),
        ..interaction_binding()
    };
    store.create_agent_interaction(&second).await.unwrap();
    assert_eq!(
        store.agent_interactions(None, 10).await.unwrap(),
        vec![first.clone(), second.clone()]
    );
    assert_eq!(
        store.agent_interactions(None, 1).await.unwrap(),
        vec![first.clone()]
    );
    assert_eq!(
        store
            .agent_interactions(Some(&first.interaction_session_id), 10)
            .await
            .unwrap(),
        vec![second]
    );

    assert_eq!(
        store
            .latest_agent_turn_completed(&first.interaction_session_id)
            .await
            .unwrap(),
        None
    );
    store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![
                session_lifecycle("started-1", AgentTimelineLifecycleStateV1::TurnStarted, 121),
                session_lifecycle(
                    "completed-1",
                    AgentTimelineLifecycleStateV1::TurnCompleted,
                    122,
                ),
                session_lifecycle("ready-1", AgentTimelineLifecycleStateV1::SessionReady, 123),
            ],
        ))
        .await
        .unwrap();
    let rows = tail(&store).await.rows;
    let completed = rows
        .iter()
        .find(|row| row.item.item_id.as_str() == "completed-1")
        .unwrap();
    assert_ne!(rows.last().unwrap().cursor, completed.cursor);
    assert_eq!(
        store
            .latest_agent_turn_completed(&first.interaction_session_id)
            .await
            .unwrap(),
        Some(completed.cursor.clone())
    );

    // When a row was written, by its position or its item, in this timeline.
    let written = async |epoch: &AgentTimelineEpochV1, row| {
        store
            .agent_timeline_row_time(&first.interaction_session_id, epoch, row)
            .await
            .unwrap()
    };
    let epoch = &completed.cursor.epoch;
    let sequence = completed.cursor.sequence;
    use crate::AgentTimelineRowKey::{Item, Sequence};
    assert_eq!(written(epoch, Sequence(sequence)).await, Some(122));
    assert_eq!(written(epoch, Item("started-1")).await, Some(121));
    assert_eq!(written(epoch, Sequence(sequence + 100)).await, None);
    assert_eq!(written(epoch, Item("nothing")).await, None);
    let older = AgentTimelineEpochV1::new("timeline-before").unwrap();
    assert_eq!(written(&older, Sequence(sequence)).await, None);
}

/// A move to another provider (#2857) goes on in the conversation the person
/// reads: the epoch stays and the new provider's rows follow the old ones,
/// also where both providers keyed an item alike, as Claude's and Codex's
/// item IDs then differ only by their prefixes. The new conversation has no
/// history of its own, so it is complete and nothing is seeded after the old
/// rows, even when the old provider's history was still incomplete. A
/// retried replacement adds nothing.
#[tokio::test]
async fn a_move_to_another_provider_keeps_the_conversation_and_both_providers_rows() {
    let temp_dir = TempDir::new().unwrap();
    let mut source = interaction_binding();
    source.provider_id = ProviderIdV1::new("claude").unwrap();
    source.history_complete = false;
    let store =
        provision_with_binding(&temp_dir.path().join("domain.sqlite"), source.clone()).await;
    let answer = |item_id: &str, markdown: &str| AgentTimelineMutationV1::Append {
        item: AgentTimelineItemDraftV1 {
            item_id: AgentTimelineItemIdV1::new(item_id).unwrap(),
            turn_id: None,
            client_message_id: None,
            provider_message_id: None,
            body: AgentTimelineItemBodyV1::Message {
                role: dure_app::AgentTimelineMessageRoleV1::Assistant,
                markdown: markdown.into(),
            },
            created_at_ms: 125,
        },
    };
    store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![answer("claude-item-same", "on Claude")],
        ))
        .await
        .unwrap();

    let codex = ProviderIdV1::new("codex").unwrap();
    let replacement = AgentRuntimeReplacementV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: source.interaction_session_id.clone(),
        expected_binding_revision: 1,
        source: runtime(1),
        source_execution_profile: source.execution_profile.clone(),
        target: runtime(2),
        target_execution_profile: AgentExecutionProfileV1::ProviderDefault,
        provider_conversation_ref: None,
        replaced_at_ms: 140,
        target_provider_id: Some(codex.clone()),
    };
    let moved = store
        .replace_agent_interaction_runtime(&replacement)
        .await
        .unwrap();
    assert_eq!(moved.provider_id, codex);
    assert_eq!(moved.provider_conversation_ref, None);
    assert_eq!(moved.timeline_epoch, source.timeline_epoch);
    assert!(moved.history_complete);
    assert_eq!(
        store
            .replace_agent_interaction_runtime(&replacement)
            .await
            .unwrap(),
        moved
    );

    let mut on_codex = provider_event(1, vec![answer("codex-item-same", "on Codex")]);
    on_codex.event.runtime = runtime(2);
    store.apply_agent_provider_event(&on_codex).await.unwrap();
    let page = tail(&store).await;
    let answers: Vec<_> = page
        .rows
        .iter()
        .filter_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::Message { markdown, .. } => Some(markdown.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(answers, ["on Claude", "on Codex"]);
    assert_eq!(page.binding, moved);
}

/// A replacement that names another provider starts that provider's own
/// conversation: without a move of the Agent's to go back from, it can't name
/// one to resume.
#[tokio::test]
async fn a_move_to_another_provider_never_resumes_a_named_conversation() {
    let temp_dir = TempDir::new().unwrap();
    let store = provision(&temp_dir.path().join("domain.sqlite")).await;
    let source = interaction_binding();
    let error = store
        .replace_agent_interaction_runtime(&AgentRuntimeReplacementV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: source.interaction_session_id.clone(),
            expected_binding_revision: 1,
            source: runtime(1),
            source_execution_profile: source.execution_profile.clone(),
            target: runtime(2),
            target_execution_profile: AgentExecutionProfileV1::ProviderDefault,
            provider_conversation_ref: Some("conversation-1".into()),
            replaced_at_ms: 140,
            target_provider_id: Some(ProviderIdV1::new("codex").unwrap()),
        })
        .await
        .unwrap_err();
    assert!(
        matches!(error, DomainStoreErrorV1::IdentityConflict { .. }),
        "{error:?}"
    );
    assert_eq!(tail(&store).await.binding, source);
}

#[tokio::test]
async fn active_turn_reads_lifecycle_index_without_parsing_message_history() {
    use sqlx::Row;

    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("indexed-timeline.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let binding = interaction_binding();
    sqlx::query(
        "WITH RECURSIVE numbers(n) AS (SELECT 100 UNION ALL SELECT n + 1 FROM numbers WHERE n < 10100) \
         INSERT INTO agent_timeline_rows (interaction_session_id, timeline_epoch, sequence, item_id, body_json, created_at_ms) \
         SELECT ?1, ?2, n, 'large-message-' || n, \
         json_object('type', 'message', 'role', 'assistant', 'markdown', printf('%8192s', 'history')), n FROM numbers",
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(binding.timeline_epoch.as_str())
    .execute(&store.pool).await.unwrap();
    // A corrupt non-lifecycle row is ignored by the active-turn lookup, as
    // before the index; a page that actually reads it still reports corruption.
    sqlx::query("UPDATE agent_timeline_rows SET body_json = '{' WHERE sequence = 100")
        .execute(&store.pool)
        .await
        .unwrap();
    let mut connection = store.pool.acquire().await.unwrap();
    let active = super::agent_timeline::active_turn_for_session(&mut connection, &binding)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(active.turn_id, start_turn().turn_id);

    let plan = sqlx::query(sqlx::AssertSqlSafe(format!(
        "EXPLAIN QUERY PLAN {}",
        super::agent_timeline::ACTIVE_TURN_SQL
    )))
    .bind(binding.interaction_session_id.as_str())
    .bind(binding.timeline_epoch.as_str())
    .fetch_all(&mut *connection)
    .await
    .unwrap();
    let details: Vec<String> = plan.iter().map(|row| row.get("detail")).collect();
    assert_eq!(
        details
            .iter()
            .filter(|line| line.contains("INDEX agent_timeline_rows_lifecycle"))
            .count(),
        5,
        "{details:?}"
    );

    let program = sqlx::query(sqlx::AssertSqlSafe(format!(
        "EXPLAIN {}",
        super::agent_timeline::ACTIVE_TURN_SQL
    )))
    .bind(binding.interaction_session_id.as_str())
    .bind(binding.timeline_epoch.as_str())
    .fetch_all(&mut *connection)
    .await
    .unwrap();
    for instruction in program {
        let function: Option<String> = instruction.get("p4");
        assert!(
            !function.is_some_and(|name| name.starts_with("json_")),
            "the indexed lookup must not parse payloads"
        );
    }
}

#[tokio::test]
async fn latest_turn_completed_reads_lifecycle_index_without_walking_history() {
    use sqlx::Row;

    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("latest-turn-completed.sqlite")).await;
    let binding = interaction_binding();

    // Seed an older epoch with a higher sequence (must be ignored), two
    // completed turns in the active epoch, and 3,000+ trailing rows after the
    // newest completed turn including a corrupt non-lifecycle row.
    for (epoch, seq, item_id, body) in [
        (
            "stale-epoch",
            9999_i64,
            "stale-completed",
            r#"{"type":"lifecycle","state":"turn_completed","detail":null}"#,
        ),
        (
            binding.timeline_epoch.as_str(),
            5_i64,
            "completed-1",
            r#"{"type":"lifecycle","state":"turn_completed","detail":null}"#,
        ),
        (
            binding.timeline_epoch.as_str(),
            20_i64,
            "completed-2",
            r#"{"type":"lifecycle","state":"turn_completed","detail":null}"#,
        ),
        (
            binding.timeline_epoch.as_str(),
            21_i64,
            "started-after",
            r#"{"type":"lifecycle","state":"turn_started","detail":null}"#,
        ),
    ] {
        sqlx::query(
            "INSERT INTO agent_timeline_rows \
             (interaction_session_id, timeline_epoch, sequence, item_id, body_json, created_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?3)",
        )
        .bind(binding.interaction_session_id.as_str())
        .bind(epoch)
        .bind(seq)
        .bind(item_id)
        .bind(body)
        .execute(&store.pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "WITH RECURSIVE numbers(n) AS (SELECT 100 UNION ALL SELECT n + 1 FROM numbers WHERE n < 3100) \
         INSERT INTO agent_timeline_rows (interaction_session_id, timeline_epoch, sequence, item_id, body_json, created_at_ms) \
         SELECT ?1, ?2, n, 'trailing-message-' || n, \
         json_object('type', 'message', 'role', 'assistant', 'markdown', printf('%8192s', 'history')), n FROM numbers",
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(binding.timeline_epoch.as_str())
    .execute(&store.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE agent_timeline_rows SET body_json = '{' WHERE sequence = 3099")
        .execute(&store.pool)
        .await
        .unwrap();
    sqlx::query("ANALYZE").execute(&store.pool).await.unwrap();

    let latest = store
        .latest_agent_turn_completed(&binding.interaction_session_id)
        .await
        .unwrap()
        .expect("newest completed turn in current epoch");
    assert_eq!(latest.epoch, binding.timeline_epoch);
    assert_eq!(latest.sequence, 20);

    let missing = store
        .latest_agent_turn_completed(&AgentInteractionSessionIdV1::new("unknown-session").unwrap())
        .await
        .unwrap();
    assert_eq!(missing, None);

    let mut connection = store.pool.acquire().await.unwrap();
    let plan = sqlx::query(sqlx::AssertSqlSafe(format!(
        "EXPLAIN QUERY PLAN {}",
        super::agent_timeline::LATEST_TURN_COMPLETED_SQL
    )))
    .bind(binding.interaction_session_id.as_str())
    .fetch_all(&mut *connection)
    .await
    .unwrap();
    let details: Vec<String> = plan.iter().map(|row| row.get("detail")).collect();
    assert!(
        details.iter().any(|line| line.contains(
            "INDEX agent_timeline_rows_lifecycle (interaction_session_id=? AND timeline_epoch=? AND lifecycle_state=?)"
        )),
        "expected point seek on partial lifecycle index: {details:?}"
    );
    assert!(
        !details
            .iter()
            .any(|line| line.contains("SCAN ") || line.contains("TEMP B-TREE")),
        "query must not scan tables or sort in a temp B-tree: {details:?}"
    );

    let program = sqlx::query(sqlx::AssertSqlSafe(format!(
        "EXPLAIN {}",
        super::agent_timeline::LATEST_TURN_COMPLETED_SQL
    )))
    .bind(binding.interaction_session_id.as_str())
    .fetch_all(&mut *connection)
    .await
    .unwrap();
    for instruction in program {
        let function: Option<String> = instruction.get("p4");
        assert!(
            !function.is_some_and(|name| name.starts_with("json_")),
            "the indexed lookup must not parse payloads"
        );
    }
}

#[tokio::test]
async fn closing_a_turn_clears_abandoned_live_text_and_starting_a_new_turn_heals_stale_rows() {
    for terminal_state in [
        AgentTimelineLifecycleStateV1::TurnCompleted,
        AgentTimelineLifecycleStateV1::TurnFailed,
        AgentTimelineLifecycleStateV1::TurnCanceled,
    ] {
        let temp_dir = TempDir::new().unwrap();
        let store = provision(&temp_dir.path().join("domain.sqlite")).await;
        store
            .record_agent_turn_intent(&start_turn(), None)
            .await
            .unwrap();
        let delta = provider_event(
            1,
            vec![AgentTimelineMutationV1::AppendText {
                fragment: AgentTimelineTextFragmentV1 {
                    stream_id: AgentTimelineStreamIdV1::new("abandoned-stream").unwrap(),
                    item_id: AgentTimelineItemIdV1::new("abandoned-item").unwrap(),
                    kind: AgentTimelineTextKindV1::Assistant,
                    fragment: "Half-written draft before steer superseded it".into(),
                    turn_id: Some(AgentTurnIdV1::new("turn-1").unwrap()),
                    client_message_id: Some(
                        AgentClientMessageIdV1::new("client-message-1").unwrap(),
                    ),
                    provider_message_id: AgentProviderMessageIdV1::new("abandoned-provider-msg")
                        .unwrap(),
                    observed_at_ms: 121,
                },
            }],
        );
        store.apply_agent_provider_event(&delta).await.unwrap();
        assert_eq!(tail(&store).await.live_text.len(), 1);

        let closed = store
            .apply_agent_provider_event(&provider_event(
                2,
                vec![AgentTimelineMutationV1::Append {
                    item: AgentTimelineItemDraftV1 {
                        item_id: AgentTimelineItemIdV1::new("turn-closed").unwrap(),
                        turn_id: Some(AgentTurnIdV1::new("turn-1").unwrap()),
                        client_message_id: Some(
                            AgentClientMessageIdV1::new("client-message-1").unwrap(),
                        ),
                        provider_message_id: None,
                        body: AgentTimelineItemBodyV1::Lifecycle {
                            state: terminal_state,
                            detail: None,
                        },
                        created_at_ms: 150,
                    },
                }],
            ))
            .await
            .unwrap();
        assert!(closed.live_text_changed);
        assert!(tail(&store).await.live_text.is_empty());
    }

    // Starting a new turn also heals any pre-existing stale live_text row from
    // an older closed turn without touching turnless live heads.
    let temp_dir = TempDir::new().unwrap();
    let store = provision(&temp_dir.path().join("heal.sqlite")).await;
    store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![
                AgentTimelineMutationV1::AppendText {
                    fragment: AgentTimelineTextFragmentV1 {
                        stream_id: AgentTimelineStreamIdV1::new("stale-turn-stream").unwrap(),
                        item_id: AgentTimelineItemIdV1::new("stale-turn-item").unwrap(),
                        kind: AgentTimelineTextKindV1::Assistant,
                        fragment: "Leftover fragment from an earlier turn".into(),
                        turn_id: Some(AgentTurnIdV1::new("old-closed-turn").unwrap()),
                        client_message_id: Some(
                            AgentClientMessageIdV1::new("old-message").unwrap(),
                        ),
                        provider_message_id: AgentProviderMessageIdV1::new("old-provider-msg")
                            .unwrap(),
                        observed_at_ms: 90,
                    },
                },
                AgentTimelineMutationV1::AppendText {
                    fragment: AgentTimelineTextFragmentV1 {
                        stream_id: AgentTimelineStreamIdV1::new("turnless-stream").unwrap(),
                        item_id: AgentTimelineItemIdV1::new("turnless-item").unwrap(),
                        kind: AgentTimelineTextKindV1::Assistant,
                        fragment: "Turnless live head".into(),
                        turn_id: None,
                        client_message_id: None,
                        provider_message_id: AgentProviderMessageIdV1::new("turnless-msg").unwrap(),
                        observed_at_ms: 95,
                    },
                },
            ],
        ))
        .await
        .unwrap();
    assert_eq!(tail(&store).await.live_text.len(), 2);

    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let after_start = tail(&store).await;
    assert_eq!(after_start.live_text.len(), 1);
    assert_eq!(
        after_start.live_text[0].stream_id.as_str(),
        "turnless-stream"
    );
}

#[tokio::test]
async fn reading_a_legacy_oversized_tool_name_normalizes_it_into_contract_bounds() {
    let dir = TempDir::new().unwrap();
    let store = provision(&dir.path().join("legacy-tool-name.sqlite")).await;
    let binding = interaction_binding();

    let oversized = format!("python3 -c 'print(\"{}\")'\nsecond line", "가".repeat(400));
    let body_json = serde_json::json!({
        "type": "tool",
        "tool_call_id": "call-legacy-1",
        "name": oversized,
        "state": "completed",
        "input": {"CommandLine": "echo hi"},
        "output": "hi"
    })
    .to_string();
    sqlx::query(
        r#"
        INSERT INTO agent_timeline_rows (
            interaction_session_id,
            timeline_epoch,
            sequence,
            item_id,
            turn_id,
            client_message_id,
            provider_message_id,
            body_json,
            created_at_ms
        ) VALUES (?1, ?2, 1, 'legacy-tool-item', NULL, NULL, NULL, ?3, 1000)
        "#,
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(binding.timeline_epoch.as_str())
    .bind(body_json)
    .execute(&store.pool)
    .await
    .unwrap();

    let read = store
        .read_agent_timeline(&AgentTimelineReadRequestV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: binding.interaction_session_id.clone(),
            direction: AgentTimelineReadDirectionV1::Tail,
            cursor: None,
            limit: 10,
        })
        .await
        .expect("legacy oversized tool.name must normalize instead of failing read");
    let AgentTimelineReadV1::Page { page } = read else {
        panic!("expected page");
    };
    assert_eq!(page.rows.len(), 1);
    let AgentTimelineItemBodyV1::Tool {
        name,
        input,
        output,
        ..
    } = &page.rows[0].item.body
    else {
        panic!("expected tool row");
    };
    assert!(name.len() <= dure_app::MAX_AGENT_TIMELINE_TOOL_NAME_BYTES_V1);
    assert!(name.ends_with('…'));
    assert!(!name.contains('\n'));
    assert_eq!(*input, Some(serde_json::json!({"CommandLine": "echo hi"})));
    assert_eq!(*output, Some(serde_json::json!("hi")));
}

/// The reads a page makes beside its rows find their row past a long turn's
/// tool calls by index, and never parse those (#4217).
#[tokio::test]
async fn a_turns_boundary_message_and_end_are_read_by_index() {
    use sqlx::Row;

    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("boundary.sqlite")).await;
    let binding = interaction_binding();
    let row = async |sequence: i64, turn: Option<&str>, body: &str| {
        sqlx::query(
            "INSERT INTO agent_timeline_rows (interaction_session_id, timeline_epoch, sequence, \
             item_id, turn_id, client_message_id, body_json, created_at_ms) \
             VALUES (?1, ?2, ?3, 'row-' || ?3, ?4, 'client-long', ?5, ?3)",
        )
        .bind(binding.interaction_session_id.as_str())
        .bind(binding.timeline_epoch.as_str())
        .bind(sequence)
        .bind(turn)
        .bind(body)
        .execute(&store.pool)
        .await
        .unwrap();
    };
    row(
        10_000,
        None,
        r#"{"type":"message","role":"user","markdown":"Do it"}"#,
    )
    .await;
    row(
        10_001,
        Some("turn-long"),
        r#"{"type":"lifecycle","state":"turn_started","detail":null}"#,
    )
    .await;
    sqlx::query(
        "WITH RECURSIVE numbers(n) AS (SELECT 10002 UNION ALL SELECT n + 1 FROM numbers WHERE n < 13000) \
         INSERT INTO agent_timeline_rows (interaction_session_id, timeline_epoch, sequence, item_id, turn_id, body_json, created_at_ms) \
         SELECT ?1, ?2, n, 'long-' || n, 'turn-long', \
         json_object('type', 'message', 'role', 'assistant', 'markdown', printf('%2048s', 'step')), n FROM numbers",
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(binding.timeline_epoch.as_str())
    .execute(&store.pool)
    .await
    .unwrap();
    // A row none of these reads wants is not parsed, even a broken one.
    sqlx::query("UPDATE agent_timeline_rows SET body_json = '{' WHERE sequence = 12000")
        .execute(&store.pool)
        .await
        .unwrap();

    let mut connection = store.pool.acquire().await.unwrap();
    let boundary = async |connection: &mut sqlx::SqliteConnection| {
        super::agent_timeline::latest_turn_boundary_on(connection, &binding)
            .await
            .unwrap()
            .unwrap()
            .cursor
            .sequence
    };
    assert_eq!(boundary(&mut connection).await, 10_001);
    // A message sent after the turn began is the newer boundary.
    row(
        13_001,
        None,
        r#"{"type":"message","role":"user","markdown":"And this"}"#,
    )
    .await;
    assert_eq!(boundary(&mut connection).await, 13_001);
    row(
        13_002,
        Some("turn-long"),
        r#"{"type":"lifecycle","state":"turn_failed","detail":"provider_error"}"#,
    )
    .await;
    let failed: Option<String> = sqlx::query_scalar(super::agent_timeline::FAILED_INPUT_SQL)
        .bind(binding.interaction_session_id.as_str())
        .bind(binding.timeline_epoch.as_str())
        .bind(13_000_i64)
        .bind("turn-long")
        .bind("client-long")
        .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
        .fetch_optional(&mut *connection)
        .await
        .unwrap();
    assert_eq!(failed.as_deref(), Some("Do it"));

    for (query, indexes) in [
        (
            super::agent_timeline::SESSION_BOUNDARY_SQL,
            &[
                "agent_timeline_rows_lifecycle_sequence (interaction_session_id=? AND timeline_epoch=?",
            ][..],
        ),
        (
            super::agent_timeline::LATEST_TURN_BOUNDARY_SQL,
            &[
                "agent_timeline_rows_lifecycle_sequence (interaction_session_id=? AND timeline_epoch=?",
                "agent_timeline_rows_user_messages (interaction_session_id=? AND timeline_epoch=?",
            ][..],
        ),
        (
            super::agent_timeline::FAILED_INPUT_SQL,
            &[
                "agent_timeline_rows_user_messages (interaction_session_id=? AND timeline_epoch=? AND sequence<?",
                // What became of a message given to the turn, by its key.
                "sqlite_autoindex_agent_turn_effects_1 (interaction_session_id=? AND client_message_id=?)",
            ][..],
        ),
        (
            super::agent_timeline::ENDED_BEHIND_ANOTHER_SQL,
            &[
                "agent_timeline_rows_lifecycle (interaction_session_id=? AND timeline_epoch=? AND lifecycle_state=? AND sequence<?",
            ][..],
        ),
        (
            super::agent_timeline::OPEN_TURNS_SQL,
            &[
                "agent_timeline_rows_lifecycle (interaction_session_id=? AND timeline_epoch=? AND lifecycle_state=?",
            ][..],
        ),
    ] {
        let plan: Vec<String> =
            sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {query}")))
                .bind(binding.interaction_session_id.as_str())
                .bind(binding.timeline_epoch.as_str())
                .fetch_all(&mut *connection)
                .await
                .unwrap()
                .iter()
                .map(|step| step.get("detail"))
                .collect();
        for index in indexes {
            assert!(
                plan.iter().any(|step| step.contains(index)),
                "{index} in {plan:#?}"
            );
        }
        assert!(
            !plan
                .iter()
                .any(|step| step.contains("SCAN agent_timeline_rows")
                    || step.contains("SCAN message")
                    || step.contains("SCAN refused")
                    || step.contains("SCAN started")
                    || step.contains("SCAN terminal")
                    || step.contains("TEMP B-TREE")),
            "{plan:#?}"
        );
    }
}
