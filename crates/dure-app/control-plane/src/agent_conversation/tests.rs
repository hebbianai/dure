use std::sync::atomic::{AtomicUsize, Ordering};

use dure_app::{
    AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentClientMessageIdV1, AgentExecutionProfileV1, AgentIdV1,
    AgentInteractionBindingV1, AgentInteractionSessionIdV1, AgentProviderRuntimeFenceV1,
    AgentRecordV1, AgentStartTurnIntentV1, AgentTimelineEpochV1, AgentTimelineItemBodyV1,
    AgentTimelineLifecycleStateV1, AgentTimelinePageV1, AgentTimelineReadDirectionV1,
    AgentTimelineReadRequestV1, AgentTimelineReadV1, AgentTimelineStore, AgentTurnEffectStateV1,
    AgentTurnFailureReasonV1, AgentTurnIdV1, DomainStore, ProjectIdV1, ProjectRecordV1,
    ProviderIdV1, WorkspaceIdV1, WorkspaceRecordV1,
};
use dure_app_sqlite::SqliteDomainStore;
use serde_json::{Value, json};
use tempfile::TempDir;

use super::*;

struct RejectingProvider {
    calls: AtomicUsize,
    store: Arc<SqliteDomainStore>,
    code: &'static str,
}

impl AgentProviderCommands for RejectingProvider {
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
            Err(AgentProviderCommandErrorV1::new(
                self.code,
                "provider rejected the turn",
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
async fn rejected_start_turn_closes_its_durable_timeline_turn() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture(&temp_dir.path().join("domain.sqlite")).await;
    let provider = RejectingProvider {
        calls: AtomicUsize::new(0),
        store: Arc::clone(&store),
        code: "provider_unavailable",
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
