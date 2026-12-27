use std::sync::atomic::{AtomicUsize, Ordering};

use dure_app::{
    AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentClientMessageIdV1, AgentExecutionProfileV1, AgentIdV1,
    AgentInteractionBindingV1, AgentInteractionSessionIdV1, AgentProviderEventCommitV1,
    AgentProviderEventIdentityV1, AgentProviderRuntimeFenceV1, AgentRecordV1,
    AgentStartTurnIntentV1, AgentTimelineEpochV1, AgentTimelineItemBodyV1,
    AgentTimelineLifecycleStateV1, AgentTimelinePageV1, AgentTimelineReadDirectionV1,
    AgentTimelineReadRequestV1, AgentTimelineReadV1, AgentTimelineStore, AgentTurnEffectStateV1,
    AgentTurnFailureReasonV1, AgentTurnIdV1, DomainStore, ProjectIdV1, ProjectRecordV1,
    ProviderIdV1, WorkspaceIdV1, WorkspaceRecordV1,
};
use dure_app_sqlite::SqliteDomainStore;
use serde_json::{Value, json};
use tempfile::TempDir;

use super::*;

struct FakeProvider {
    calls: AtomicUsize,
    store: Arc<SqliteDomainStore>,
    start_error: Option<&'static str>,
}

#[test]
fn a_long_provider_failure_still_reaches_the_clients() {
    // A provider's own sentence can span lines and run past what the app's
    // and the CLI's readers take; they then call the whole answer malformed.
    let detail = format!("thread/resume failed:\nCaused by: {}", "é".repeat(400));
    let error = AgentProviderCommandErrorV1::new("managed_provider_launch_failed", detail);
    let response = crate::backend_error_body(crate::agent_conversation_api_error(
        AgentConversationErrorV1::Provider(error).into(),
    ));
    let message = response["message"].as_str().unwrap();
    assert!(message.len() <= 512, "{} bytes", message.len());
    assert!(!message.chars().any(char::is_control), "{message}");
    assert!(
        message.starts_with(
            "provider command managed_provider_launch_failed: thread/resume failed: Caused by: éé"
        ),
        "{message}"
    );
    assert!(message.ends_with("é…"), "{message}");
    assert_eq!(
        response["details"]["providerCode"],
        "managed_provider_launch_failed"
    );
}

#[test]
fn a_refusal_without_words_says_its_code() {
    let response = crate::backend_error_body(crate::BackendDispatchError {
        code: "agent_conversation_provider_failed".into(),
        message: "\n\t".into(),
        details: None,
        disposition: crate::BackendFailureDispositionV1::Terminal,
    });
    assert_eq!(response["message"], "agent_conversation_provider_failed");
}

#[test]
fn oversized_provider_diagnostic_still_fits_the_durable_failure_receipt() {
    let error = AgentProviderCommandErrorV1::new("x".repeat(1000), "\0💥".repeat(100_000));
    assert_eq!(error.code, format!("{}…", "x".repeat(256)));
    assert_eq!(error.detail, format!("{}…", "\0💥".repeat(4096)));
    let completion = AgentCompleteTurnEffectV1 {
        schema_version: 1,
        interaction_session_id: intent().interaction_session_id,
        runtime: runtime(),
        client_message_id: intent().client_message_id,
        state: AgentTurnEffectStateV1::Failed,
        provider_receipt: Some(error.receipt()),
        updated_at_ms: 11,
    };
    completion.validate().unwrap();
    assert!(
        serde_json::to_vec(completion.provider_receipt.as_ref().unwrap())
            .unwrap()
            .len()
            < dure_app::MAX_AGENT_TIMELINE_JSON_BYTES_V1
    );
}

impl AgentProviderCommands for FakeProvider {
    fn start_turn<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        _intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let page = self
                .store
                .read_agent_timeline(&AgentTimelineReadRequestV1 {
                    schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                    interaction_session_id: binding.interaction_session_id.clone(),
                    direction: AgentTimelineReadDirectionV1::Tail,
                    cursor: None,
                    limit: 8,
                })
                .await
                .map_err(|error| AgentProviderCommandErrorV1::new("store", error.to_string()))?;
            let AgentTimelineReadV1::Page { page } = page else {
                return Err(AgentProviderCommandErrorV1::new(
                    "reset",
                    "unexpected reset",
                ));
            };
            if page.rows.len() != 2 {
                return Err(AgentProviderCommandErrorV1::new(
                    "commit_order",
                    "prompt was not durable before the provider effect",
                ));
            }
            if let Some(code) = self.start_error {
                return Err(AgentProviderCommandErrorV1::new(
                    code,
                    "provider rejected the turn",
                ));
            }
            Ok(json!({ "acceptedEventSequence": 1 }))
        })
    }

    fn steers(&self) -> bool {
        true
    }

    /// Refuses as a provider does whose turn ended as the steer arrived.
    fn steer_turn<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
        _intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async {
            Err(AgentProviderCommandErrorV1::new(
                "turn_not_running",
                "the turn already ended",
            ))
        })
    }

    fn answer_pending<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
        _intent: &'a AgentPendingAnswerIntentV1,
        _request: &'a AgentPendingRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async { Ok(Value::Null) })
    }

    fn interrupt_turn<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
        _request: &'a AgentInterruptTurnRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async { Ok(Value::Null) })
    }
}

fn runtime() -> AgentProviderRuntimeFenceV1 {
    AgentProviderRuntimeFenceV1 {
        runtime_generation: "runtime-fake-1".into(),
        provider_epoch: "epoch-fake-1".into(),
    }
}

async fn fixture(path: &std::path::Path) -> Arc<SqliteDomainStore> {
    let store = Arc::new(SqliteDomainStore::open(path).await.unwrap());
    store
        .upsert_project(&ProjectRecordV1 {
            project_id: ProjectIdV1::new("project-fake").unwrap(),
            root_path: "/workspace/fake".into(),
            display_name: "Fake".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    store
        .upsert_workspace(&WorkspaceRecordV1 {
            workspace_id: WorkspaceIdV1::new("workspace-fake").unwrap(),
            project_id: ProjectIdV1::new("project-fake").unwrap(),
            root_path: "/workspace/fake/.worktrees/agent".into(),
            base_commit_sha: None,
            created_at_ms: 2,
            updated_at_ms: 2,
        })
        .await
        .unwrap();
    store
        .upsert_agent(&AgentRecordV1 {
            agent_id: AgentIdV1::new("agent-fake").unwrap(),
            workspace_id: WorkspaceIdV1::new("workspace-fake").unwrap(),
            provider_id: ProviderIdV1::new("provider.fake").unwrap(),
            display_name: "Fake".into(),
            created_at_ms: 3,
            updated_at_ms: 3,
        })
        .await
        .unwrap();
    store
        .create_agent_interaction(&AgentInteractionBindingV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-fake").unwrap(),
            agent_id: AgentIdV1::new("agent-fake").unwrap(),
            provider_id: ProviderIdV1::new("provider.fake").unwrap(),
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            provider_conversation_ref: None,
            runtime: runtime(),
            timeline_epoch: AgentTimelineEpochV1::new("timeline-fake").unwrap(),
            binding_revision: 1,
            history_complete: true,
            created_at_ms: 4,
            updated_at_ms: 4,
        })
        .await
        .unwrap();
    store
}

fn intent() -> AgentStartTurnIntentV1 {
    AgentStartTurnIntentV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: AgentInteractionSessionIdV1::new("interaction-fake").unwrap(),
        runtime: runtime(),
        turn_id: AgentTurnIdV1::new("turn-fake-1").unwrap(),
        client_message_id: AgentClientMessageIdV1::new("message-fake-1").unwrap(),
        input: "Persist me first".into(),
        requested_at_ms: 10,
    }
}

async fn timeline(service: &AgentConversationService<SqliteDomainStore>) -> AgentTimelinePageV1 {
    let AgentTimelineReadV1::Page { page } = service
        .read(&AgentTimelineReadRequestV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-fake").unwrap(),
            direction: AgentTimelineReadDirectionV1::Tail,
            cursor: None,
            limit: 8,
        })
        .await
        .unwrap()
    else {
        panic!("timeline unexpectedly reset");
    };
    *page
}

#[tokio::test]
async fn fake_provider_conformance_commits_before_effect_and_never_replays_a_prompt() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture(&temp_dir.path().join("domain.sqlite")).await;
    let provider = FakeProvider {
        calls: AtomicUsize::new(0),
        store: Arc::clone(&store),
        start_error: None,
    };
    let service = AgentConversationService::new(Arc::clone(&store));
    let mut subscription = service.subscribe();
    let receipt = service
        .start_turn(&provider, &intent(), None)
        .await
        .unwrap();
    assert_eq!(receipt.state, AgentTurnEffectStateV1::Accepted);
    assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
    let notification = subscription.recv().await.unwrap();
    assert_eq!(notification.timeline_cursor.sequence, 2);

    let mut retried_intent = intent();
    retried_intent.requested_at_ms = 999;
    let retry = service
        .start_turn(&provider, &retried_intent, None)
        .await
        .unwrap();
    assert_eq!(retry.state, AgentTurnEffectStateV1::Accepted);
    assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
}

/// A provider that says when it was asked to stop.
struct StopsWhenAsked {
    asked: tokio::sync::Notify,
}

impl AgentProviderCommands for StopsWhenAsked {
    fn start_turn<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
        _intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async { Ok(Value::Null) })
    }

    fn answer_pending<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
        _intent: &'a AgentPendingAnswerIntentV1,
        _request: &'a AgentPendingRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async { Ok(Value::Null) })
    }

    fn interrupt_turn<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
        _request: &'a AgentInterruptTurnRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        self.asked.notify_one();
        Box::pin(async { Ok(Value::Null) })
    }
}

/// A Stop does not wait for the store (#3633). While another connection
/// holds the store's write lock, the provider is asked at once, and the Stop
/// is kept when the lock is free.
#[tokio::test]
async fn a_stop_is_asked_of_the_provider_while_the_store_is_busy() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture(&temp_dir.path().join("domain.sqlite")).await;
    let service = AgentConversationService::new(Arc::clone(&store));
    let turn = intent();
    store.record_agent_turn_intent(&turn, None).await.unwrap();
    let request = AgentInterruptTurnRequestV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: turn.interaction_session_id,
        runtime: runtime(),
        turn_id: turn.turn_id,
        client_message_id: turn.client_message_id,
        interrupt_request_id: "stop-while-busy".into(),
        requested_at_ms: 11,
    };
    let provider = StopsWhenAsked {
        asked: tokio::sync::Notify::new(),
    };
    let other = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(store.database_path()),
    )
    .await
    .unwrap();
    let mut writer = other.acquire().await.unwrap();
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut *writer)
        .await
        .unwrap();

    let stop = service.interrupt_turn(&provider, &request);
    tokio::pin!(stop);
    let mut answered = None;
    // Well inside the time a write waits for the store's lock.
    let asked = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        tokio::select! {
            answer = &mut stop => {
                answered = Some(answer);
                false
            }
            () = provider.asked.notified() => true,
        }
    })
    .await;
    sqlx::query("ROLLBACK").execute(&mut *writer).await.unwrap();
    let answer = match answered {
        Some(answer) => answer,
        None => stop.await,
    };

    assert!(matches!(asked, Ok(true)), "the Stop waited for the store");
    answer.unwrap();
    assert!(
        !store.record_agent_turn_stop_asked(&request).await.unwrap(),
        "the Stop was not kept once the store was free"
    );
}

#[tokio::test]
async fn competing_start_never_reaches_provider_or_changes_the_running_turn() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture(&temp_dir.path().join("domain.sqlite")).await;
    let provider = FakeProvider {
        calls: AtomicUsize::new(0),
        store: Arc::clone(&store),
        start_error: None,
    };
    let service = AgentConversationService::new(Arc::clone(&store));
    service
        .start_turn(&provider, &intent(), None)
        .await
        .unwrap();
    let mut competing = intent();
    competing.turn_id = AgentTurnIdV1::new("turn-teammate").unwrap();
    competing.client_message_id = AgentClientMessageIdV1::new("message-teammate").unwrap();
    let failure = service.start_turn(&provider, &competing, None).await;
    assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
    assert!(matches!(
        failure,
        Err(AgentConversationErrorV1::Store(
            DomainStoreErrorV1::IdentityConflict { .. }
        ))
    ));
    let page = timeline(&service).await;
    assert_eq!(page.rows.len(), 2);
    assert_eq!(page.active_turn.unwrap().turn_id, intent().turn_id);
}

#[tokio::test]
async fn confirmed_answer_notifies_the_committed_timeline_and_pending_snapshot() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture(&temp_dir.path().join("domain.sqlite")).await;
    let turn = intent();
    let request = dure_app::AgentPendingRequestDraftV1 {
        request_id: dure_app::AgentInteractionRequestIdV1::new("question-1").unwrap(),
        kind: dure_app::AgentPendingRequestKindV1::Question,
        turn_id: Some(turn.turn_id.clone()),
        client_message_id: turn.client_message_id.clone(),
        payload: json!({ "input": { "questions": [] } }),
        created_at_ms: 10,
    };
    store
        .apply_agent_provider_event(&AgentProviderEventCommitV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: turn.interaction_session_id.clone(),
            event: AgentProviderEventIdentityV1 {
                runtime: runtime(),
                sequence: 1,
            },
            source_fingerprint: "pending-question".into(),
            mutations: vec![dure_app::AgentTimelineMutationV1::PutPending {
                request: request.clone(),
            }],
            recorded_at_ms: 10,
        })
        .await
        .unwrap();
    let service = AgentConversationService::new(Arc::clone(&store));
    let provider = FakeProvider {
        calls: AtomicUsize::new(0),
        store,
        start_error: None,
    };
    let mut subscription = service.subscribe();
    let answer = json!({ "answers": { "database": "SQLite" } });
    service
        .answer_pending(
            &provider,
            &AgentPendingAnswerIntentV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: turn.interaction_session_id,
                runtime: runtime(),
                request_id: request.request_id,
                client_message_id: turn.client_message_id,
                idempotency_key: "answer-1".into(),
                answer: answer.clone(),
                requested_at_ms: 11,
            },
        )
        .await
        .unwrap();
    let notification = subscription.try_recv().unwrap();
    assert_eq!(
        notification.kinds,
        vec![
            AgentConversationNotificationKindV1::Timeline,
            AgentConversationNotificationKindV1::PendingRequests
        ]
    );
    let page = timeline(&service).await;
    assert!(page.pending_requests.is_empty());
    assert_eq!(page.final_cursor, notification.timeline_cursor);
    assert!(
        matches!(&page.rows.last().unwrap().item.body, AgentTimelineItemBodyV1::PendingAnswer { answer: recorded, .. } if recorded == &answer)
    );
}

#[tokio::test]
async fn rejected_start_turn_closes_its_durable_timeline_turn() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture(&temp_dir.path().join("domain.sqlite")).await;
    let provider = FakeProvider {
        calls: AtomicUsize::new(0),
        store: Arc::clone(&store),
        start_error: Some("provider_unavailable"),
    };
    let service = AgentConversationService::new(Arc::clone(&store));
    let mut subscription = service.subscribe();

    let error = service
        .start_turn(&provider, &intent(), None)
        .await
        .unwrap_err();
    assert!(matches!(error, AgentConversationErrorV1::Provider(_)));
    assert_eq!(provider.calls.load(Ordering::SeqCst), 1);

    let page = timeline(&service).await;
    assert_eq!(page.active_turn, None);
    assert_eq!(page.rows.len(), 3);
    assert_eq!(
        page.rows.last().unwrap().item.body,
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::TurnFailed,
            detail: Some(AgentTurnFailureReasonV1::ProviderError.as_token().into()),
        }
    );

    assert_eq!(
        subscription.recv().await.unwrap().timeline_cursor.sequence,
        2
    );
    assert_eq!(
        subscription.recv().await.unwrap().timeline_cursor.sequence,
        3
    );

    let response = crate::backend_error_body(crate::agent_conversation_api_error(error.into()));
    let replay = service
        .start_turn(&provider, &intent(), None)
        .await
        .unwrap();
    assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
    assert_eq!(replay.state, AgentTurnEffectStateV1::Failed);
    assert!(!replay.newly_prepared);
    assert_eq!(
        json!({
            "message": response["message"],
            "details": response["details"],
            "receipt": replay.provider_receipt,
        }),
        json!({
            "message": "provider command provider_unavailable: provider rejected the turn",
            "details": { "disposition": "terminal", "providerCode": "provider_unavailable" },
            "receipt": { "errorCode": "provider_unavailable", "errorDetail": "provider rejected the turn" },
        }),
        "The original failure explanation must survive the response and an idempotent replay",
    );
}

#[tokio::test]
async fn rejected_steer_keeps_the_running_turn_open() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture(&temp_dir.path().join("domain.sqlite")).await;
    let provider = FakeProvider {
        calls: AtomicUsize::new(0),
        store: Arc::clone(&store),
        start_error: None,
    };
    let service = AgentConversationService::new(Arc::clone(&store));
    service
        .start_turn(&provider, &intent(), None)
        .await
        .unwrap();

    let mut steer = intent();
    steer.client_message_id = AgentClientMessageIdV1::new("message-steer-1").unwrap();
    steer.input = "also cover the rejected path".into();
    steer.requested_at_ms = 20;
    let error = service
        .steer_turn(&provider, &steer, None)
        .await
        .unwrap_err();
    assert!(matches!(error, AgentConversationErrorV1::Provider(_)));

    let page = timeline(&service).await;
    assert_eq!(
        page.active_turn,
        Some(dure_app::AgentTimelineActiveTurnV1 {
            turn_id: AgentTurnIdV1::new("turn-fake-1").unwrap(),
            client_message_id: AgentClientMessageIdV1::new("message-fake-1").unwrap(),
        })
    );
    assert_eq!(page.rows.len(), 3);
    assert!(page.rows.iter().all(|row| !matches!(
        row.item.body,
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::TurnFailed,
            ..
        }
    )));
}

#[tokio::test]
async fn client_detach_does_not_stop_commits_and_a_new_service_replays_durable_state() {
    let temp_dir = TempDir::new().unwrap();
    let path = temp_dir.path().join("domain.sqlite");
    let store = fixture(&path).await;
    let service = AgentConversationService::new(Arc::clone(&store));
    let detached = service.subscribe();
    drop(detached);
    service
        .commit_provider_event(&AgentProviderEventCommitV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-fake").unwrap(),
            event: AgentProviderEventIdentityV1 {
                runtime: runtime(),
                sequence: 1,
            },
            source_fingerprint: "fake-source-1".into(),
            mutations: vec![],
            recorded_at_ms: 20,
        })
        .await
        .unwrap();
    drop(service);
    store.close().await;
    drop(store);

    let reopened = Arc::new(SqliteDomainStore::open(&path).await.unwrap());
    let service = AgentConversationService::new(reopened);
    let AgentTimelineReadV1::Page { page } = service
        .read(&AgentTimelineReadRequestV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-fake").unwrap(),
            direction: AgentTimelineReadDirectionV1::Tail,
            cursor: None,
            limit: 8,
        })
        .await
        .unwrap()
    else {
        panic!("reopened timeline unexpectedly reset");
    };
    assert_eq!(page.final_cursor.sequence, 0);
}

#[tokio::test]
async fn current_runtime_exit_publishes_a_reconnect_invalidation() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture(&temp_dir.path().join("domain.sqlite")).await;
    let service = AgentConversationService::new(store);
    let binding = service
        .binding(&AgentInteractionSessionIdV1::new("interaction-fake").unwrap())
        .await
        .unwrap()
        .unwrap();
    let mut subscription = service.subscribe();

    service.invalidate_runtime(&binding).await.unwrap();

    let notification = subscription.recv().await.unwrap();
    assert_eq!(
        notification.interaction_session_id,
        binding.interaction_session_id
    );
    assert_eq!(notification.timeline_cursor.sequence, 0);
    assert_eq!(
        notification.kinds,
        vec![AgentConversationNotificationKindV1::Runtime]
    );
}

#[tokio::test]
async fn conditional_continuation_executes_once_and_rejects_an_obsolete_observation() {
    let root = TempDir::new().unwrap();
    let store = fixture(&root.path().join("continuation.sqlite")).await;
    let provider = FakeProvider {
        calls: AtomicUsize::new(0),
        store: Arc::clone(&store),
        start_error: None,
    };
    let service = AgentConversationService::new(Arc::clone(&store));
    let mut request = dure_app::AgentContinueTurnRequestV1 {
        intent: intent(),
        expected_cursor: timeline(&service).await.final_cursor,
    };
    let accepted = service
        .continue_turn(&provider, &request)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(accepted.state, AgentTurnEffectStateV1::Accepted);
    let replay = service
        .continue_turn(&provider, &request)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(replay.state, AgentTurnEffectStateV1::Accepted);
    assert!(!replay.newly_prepared);
    store
        .apply_agent_provider_event(&AgentProviderEventCommitV1 {
            schema_version: 1,
            interaction_session_id: request.intent.interaction_session_id.clone(),
            event: AgentProviderEventIdentityV1 {
                runtime: runtime(),
                sequence: 1,
            },
            source_fingerprint: "completed-fixture".into(),
            mutations: vec![dure_app::AgentTimelineMutationV1::Append {
                item: dure_app::AgentTimelineItemDraftV1 {
                    item_id: dure_app::AgentTimelineItemIdV1::new("completed-fixture").unwrap(),
                    turn_id: Some(request.intent.turn_id.clone()),
                    client_message_id: Some(request.intent.client_message_id.clone()),
                    provider_message_id: None,
                    body: AgentTimelineItemBodyV1::Lifecycle {
                        state: AgentTimelineLifecycleStateV1::TurnCompleted,
                        detail: None,
                    },
                    created_at_ms: 12,
                },
            }],
            recorded_at_ms: 12,
        })
        .await
        .unwrap();
    let before = timeline(&service).await;
    assert!(before.active_turn.is_none());
    request.intent.turn_id = AgentTurnIdV1::new("retained-turn").unwrap();
    request.intent.client_message_id = AgentClientMessageIdV1::new("retained-input").unwrap();
    assert!(
        service
            .continue_turn(&provider, &request)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
    assert_eq!(timeline(&service).await, before);
}

#[tokio::test]
async fn conditional_continuation_preserves_pending_receipts_without_provider_replay() {
    let root = TempDir::new().unwrap();
    let store = fixture(&root.path().join("continuation.sqlite")).await;
    let provider = FakeProvider {
        calls: AtomicUsize::new(0),
        store: Arc::clone(&store),
        start_error: None,
    };
    let service = AgentConversationService::new(Arc::clone(&store));
    let request = dure_app::AgentContinueTurnRequestV1 {
        intent: intent(),
        expected_cursor: timeline(&service).await.final_cursor,
    };
    store
        .prepare_agent_continuation_turn(&request)
        .await
        .unwrap()
        .unwrap();
    let replay = service
        .continue_turn(&provider, &request)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(replay.state, AgentTurnEffectStateV1::Uncertain);
    assert!(!replay.newly_prepared);
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn state_notifications_skip_live_text_only_bursts_without_lagging() {
    let root = TempDir::new().unwrap();
    let store = fixture(&root.path().join("state-notifications.sqlite")).await;
    let service = AgentConversationService::new(Arc::clone(&store));
    let mut state_rx = service.subscribe_state();
    let mut all_rx = service.subscribe();
    let session_id = intent().interaction_session_id;
    let cursor = timeline(&service).await.final_cursor;

    // Emit more LiveText-only notifications than the channel capacity so a raw
    // subscriber lags, while state_rx remains completely unlagged.
    for _ in 0..(SUBSCRIPTION_CAPACITY + 64) {
        service.publish_after_commit(
            session_id.clone(),
            cursor.clone(),
            vec![AgentConversationNotificationKindV1::LiveText],
        );
    }
    service.publish_after_commit(
        session_id,
        cursor,
        vec![AgentConversationNotificationKindV1::Timeline],
    );

    assert!(matches!(
        all_rx.try_recv(),
        Err(broadcast::error::TryRecvError::Lagged(_))
    ));
    let received = state_rx.try_recv().expect("state change delivered cleanly");
    assert_eq!(
        received.kinds,
        vec![AgentConversationNotificationKindV1::Timeline]
    );
    assert!(matches!(
        state_rx.try_recv(),
        Err(broadcast::error::TryRecvError::Empty)
    ));
}
