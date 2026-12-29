use std::collections::VecDeque;
use std::sync::Mutex;

use dure_app::{
    AgentExecutionProfileV1, AgentIdV1, AgentInteractionBindingV1, AgentInteractionSessionIdV1,
    AgentProviderRuntimeFenceV1, AgentRecordV1, AgentTimelineEpochV1, AgentTimelineReadDirectionV1,
    AgentTimelineReadRequestV1, AgentTimelineReadV1, AgentTimelineStore, DomainStore, ProjectIdV1,
    ProjectRecordV1, ProviderIdV1, WorkspaceIdV1, WorkspaceRecordV1,
};
use dure_app_sqlite::SqliteDomainStore;
use tempfile::TempDir;

use super::*;

#[derive(Clone)]
struct FakeTransport {
    state: Arc<Mutex<FakeTransportState>>,
    store: Arc<SqliteDomainStore>,
}

struct FakeTransportState {
    history_ack_failures: usize,
    history: Value,
    /// The host lets a Query's history go once it is acknowledged.
    history_released: bool,
    calls: Vec<(String, Value)>,
    pending: VecDeque<Value>,
    replay: VecDeque<Value>,
}

impl FakeTransport {
    fn new(
        store: Arc<SqliteDomainStore>,
        replay: impl IntoIterator<Item = Value>,
        pending: impl IntoIterator<Item = Value>,
    ) -> Self {
        Self {
            state: Arc::new(Mutex::new(FakeTransportState {
                history_ack_failures: 0,
                history_released: false,
                history: json!({
                    "status": "complete",
                    "offset": 0,
                    "nextOffset": 2,
                    "hasMore": false,
                    "items": [
                        {
                            "sourceId": "history-user-1:message:0",
                            "createdAtMs": 10,
                            "providerMessageId": null,
                            "body": {
                                "type": "message",
                                "role": "user",
                                "markdown": "prior question"
                            }
                        },
                        {
                            "sourceId": "history-assistant-1:text:0",
                            "createdAtMs": 11,
                            "providerMessageId": "history-assistant-message-1",
                            "body": {
                                "type": "message",
                                "role": "assistant",
                                "markdown": "prior answer"
                            }
                        }
                    ]
                }),
                calls: Vec::new(),
                pending: pending.into_iter().collect(),
                replay: replay.into_iter().collect(),
            })),
            store,
        }
    }
}

impl ClaudeDch1Transport for FakeTransport {
    fn call<'a>(&'a self, action: &'a str, payload: Value) -> ClaudeDch1TransportFuture<'a> {
        let response = {
            let mut state = self.state.lock().unwrap();
            state.calls.push((action.into(), payload.clone()));
            match action {
                "replay" => state
                    .replay
                    .pop_front()
                    .ok_or_else(|| ClaudeTimelineBridgeError::new("fixture_replay_exhausted")),
                "pending_snapshot" => state
                    .pending
                    .pop_front()
                    .ok_or_else(|| ClaudeTimelineBridgeError::new("fixture_pending_exhausted")),
                "history_page" if state.history_released => {
                    Err(ClaudeTimelineBridgeError::new(HISTORY_RELEASED))
                }
                "history_page" => Ok(state.history.clone()),
                "ack_history" => {
                    // A lost response still released the history.
                    state.history_released = true;
                    if state.history_ack_failures > 0 {
                        state.history_ack_failures -= 1;
                        Err(ClaudeTimelineBridgeError::new(
                            "fixture_history_ack_response_lost",
                        ))
                    } else {
                        Ok(Value::Null)
                    }
                }
                "ack" => Ok(Value::Null),
                "start_turn" => Ok(json!({
                    "acceptedEventSequence": 4,
                    "clientMessageId": "client-claude-1"
                })),
                "answer_interaction" => Ok(json!({
                    "outcome": "allow",
                    "requestId": "request-claude-1"
                })),
                "interrupt_turn" => Ok(json!({ "receiptAvailable": true })),
                _ => Err(ClaudeTimelineBridgeError::new("fixture_action_unknown")),
            }
        };
        Box::pin(async move {
            if action == "ack" {
                let sequence = payload
                    .get("sequence")
                    .and_then(Value::as_i64)
                    .ok_or_else(|| ClaudeTimelineBridgeError::new("fixture_ack_invalid"))?;
                // The Query the conversation is bound to now: a relaunched
                // one acknowledges its own events.
                let interaction = AgentInteractionSessionIdV1::new("interaction-claude").unwrap();
                let bound = self
                    .store
                    .agent_interaction(&interaction)
                    .await
                    .map_err(|error| ClaudeTimelineBridgeError::new(error.to_string()))?
                    .ok_or_else(|| ClaudeTimelineBridgeError::new("fixture_binding_missing"))?;
                let cursor = self
                    .store
                    .agent_provider_cursor(&interaction, &bound.runtime)
                    .await
                    .map_err(|error| ClaudeTimelineBridgeError::new(error.to_string()))?;
                if cursor.committed_through_sequence < sequence {
                    return Err(ClaudeTimelineBridgeError::new("ack_before_commit"));
                }
            }
            response
        })
    }
}

fn identity() -> ClaudeDch1QueryIdentity {
    ClaudeDch1QueryIdentity {
        runtime_generation: "runtime-claude-1".into(),
        query_epoch: "query-claude-1".into(),
        relay_id: "relay-claude-1".into(),
    }
}

fn runtime() -> AgentProviderRuntimeFenceV1 {
    AgentProviderRuntimeFenceV1 {
        runtime_generation: identity().runtime_generation,
        provider_epoch: identity().query_epoch,
    }
}

async fn fixture_with_provider_ref(
    path: &std::path::Path,
    provider_conversation_ref: Option<&str>,
) -> Arc<SqliteDomainStore> {
    fixture_with_history_state(path, provider_conversation_ref, true).await
}

async fn fixture_with_history_state(
    path: &std::path::Path,
    provider_conversation_ref: Option<&str>,
    history_complete: bool,
) -> Arc<SqliteDomainStore> {
    let store = Arc::new(SqliteDomainStore::open(path).await.unwrap());
    store
        .upsert_project(&ProjectRecordV1 {
            project_id: ProjectIdV1::new("project-claude").unwrap(),
            root_path: "/workspace/claude".into(),
            display_name: "Claude".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    store
        .upsert_workspace(&WorkspaceRecordV1 {
            workspace_id: WorkspaceIdV1::new("workspace-claude").unwrap(),
            project_id: ProjectIdV1::new("project-claude").unwrap(),
            root_path: "/workspace/claude/.worktrees/agent".into(),
            base_commit_sha: None,
            created_at_ms: 2,
            updated_at_ms: 2,
        })
        .await
        .unwrap();
    store
        .upsert_agent(&AgentRecordV1 {
            agent_id: AgentIdV1::new("agent-claude").unwrap(),
            workspace_id: WorkspaceIdV1::new("workspace-claude").unwrap(),
            provider_id: ProviderIdV1::new("claude").unwrap(),
            display_name: "Claude".into(),
            created_at_ms: 3,
            updated_at_ms: 3,
        })
        .await
        .unwrap();
    store
        .create_agent_interaction(&AgentInteractionBindingV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
            agent_id: AgentIdV1::new("agent-claude").unwrap(),
            provider_id: ProviderIdV1::new("claude").unwrap(),
            execution_profile: AgentExecutionProfileV1::CredentialReference {
                reference_id: "credential.claude-a".into(),
                credential_generation: Some("credential-generation-1".into()),
            },
            provider_conversation_ref: provider_conversation_ref.map(str::to_owned),
            runtime: runtime(),
            timeline_epoch: AgentTimelineEpochV1::new("timeline-claude-1").unwrap(),
            binding_revision: 1,
            history_complete,
            created_at_ms: 4,
            updated_at_ms: 4,
        })
        .await
        .unwrap();
    store
}

fn claude_event(sequence: i64, kind: &str, payload: Value) -> ClaudeDch1EventFrame {
    ClaudeDch1EventFrame {
        identity: identity(),
        event: ClaudeDch1ProviderEvent {
            sequence,
            kind: kind.into(),
            payload,
        },
    }
}

fn claude_session_initialized(sequence: i64) -> ClaudeDch1EventFrame {
    claude_event(
        sequence,
        "provider_session_initialized",
        json!({
            "apiKeySource": "none",
            "claudeCodeVersion": "2.1.234",
            "cwd": "/workspace/claude/.worktrees/agent",
            "model": "claude-sonnet-4-6",
            "permissionMode": "default",
            "providerSessionId": "session-claude-1"
        }),
    )
}

fn bridge_over(
    store: &Arc<SqliteDomainStore>,
) -> ClaudeTimelineBridge<SqliteDomainStore, FakeTransport> {
    ClaudeTimelineBridge::new(
        Arc::new(AgentConversationService::new(Arc::clone(store))),
        FakeTransport::new(Arc::clone(store), [], []),
        AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
        identity(),
    )
    .unwrap()
}

async fn tail(store: &SqliteDomainStore) -> dure_app::AgentTimelinePageV1 {
    let AgentTimelineReadV1::Page { page } = store
        .read_agent_timeline(&AgentTimelineReadRequestV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
            direction: AgentTimelineReadDirectionV1::Tail,
            cursor: None,
            limit: 128,
        })
        .await
        .unwrap()
    else {
        panic!("tail unexpectedly reset");
    };
    *page
}
