use dure_app::*;
use dure_app_sqlite::SqliteDomainStore;
use std::sync::Arc;

use super::test_support::*;
use super::*;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use tempfile::TempDir;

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
