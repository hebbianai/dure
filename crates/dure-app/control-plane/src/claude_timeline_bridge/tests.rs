use std::collections::VecDeque;
use std::sync::Mutex;

use dure_app::{
    AgentExecutionProfileV1, AgentIdV1, AgentInteractionBindingV1, AgentInteractionSessionIdV1,
    AgentProviderRuntimeFenceV1, AgentRecordV1, AgentTimelineEpochV1, AgentTimelineItemBodyV1,
    AgentTimelineMessageRoleV1, AgentTimelineReadDirectionV1, AgentTimelineReadRequestV1,
    AgentTimelineReadV1, AgentTimelineStore, AgentTimelineToolStateV1, DomainStore, ProjectIdV1,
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

    fn calls(&self) -> Vec<(String, Value)> {
        self.state.lock().unwrap().calls.clone()
    }

    fn fail_history_acks(self, count: usize) -> Self {
        self.state.lock().unwrap().history_ack_failures = count;
        self
    }

    fn with_history(self, history: Value) -> Self {
        self.state.lock().unwrap().history = history;
        self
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

#[tokio::test]
async fn incomplete_history_releases_the_snapshot_and_continues_live_replay() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture_with_history_state(
        &temp_dir.path().join("domain.sqlite"),
        Some("session-claude-1"),
        false,
    )
    .await;
    let transport = FakeTransport::new(
        Arc::clone(&store),
        [json!({
            "events": [],
            "gap": null,
            "hasMore": false,
            "latestSequence": 0,
            "nextAfterSequence": 0
        })],
        [json!({
            "observedThroughSequence": 0,
            "requests": []
        })],
    )
    .with_history(json!({
        "status": "incomplete",
        "offset": 0,
        "nextOffset": 0,
        "hasMore": false,
        "items": [],
        "reason": "history_unavailable"
    }));
    let bridge = ClaudeTimelineBridge::new(
        Arc::new(AgentConversationService::new(Arc::clone(&store))),
        transport.clone(),
        AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
        identity(),
    )
    .unwrap();

    bridge.reconcile().await.unwrap();
    let page = tail(&store).await;
    assert!(!page.binding.history_complete);
    assert!(page.rows.is_empty());
    assert_eq!(
        transport
            .calls()
            .into_iter()
            .map(|(action, _)| action)
            .collect::<Vec<_>>(),
        vec!["history_page", "ack_history", "replay", "pending_snapshot"]
    );
}

/// A conversation longer than one snapshot arrives as its newest window behind
/// a history boundary. Chat shows that window instead of an empty timeline,
/// keeps the history incomplete, and never asks for it again.
#[tokio::test]
async fn windowed_history_commits_behind_its_boundary_and_is_never_reseeded() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture_with_history_state(
        &temp_dir.path().join("domain.sqlite"),
        Some("session-claude-1"),
        false,
    )
    .await;
    let replay = || {
        json!({
            "events": [],
            "gap": null,
            "hasMore": false,
            "latestSequence": 0,
            "nextAfterSequence": 0
        })
    };
    let pending = || json!({ "observedThroughSequence": 0, "requests": [] });
    let transport = FakeTransport::new(
        Arc::clone(&store),
        [replay(), replay()],
        [pending(), pending()],
    )
    .with_history(json!({
        "status": "complete",
        "offset": 0,
        "nextOffset": 2,
        "hasMore": false,
        "items": [
            {
                "sourceId": "history-boundary",
                "createdAtMs": 10,
                "providerMessageId": null,
                "body": {
                    "type": "history_boundary",
                    "reason": "provider_history_truncated",
                    "requested_after_provider_sequence": 0,
                    "dropped_through_provider_sequence": 900
                }
            },
            {
                "sourceId": "history-assistant-901:message:0",
                "createdAtMs": 10,
                "providerMessageId": "msg_901",
                "body": {
                    "type": "message",
                    "role": "assistant",
                    "markdown": "the newest answer"
                }
            }
        ]
    }));
    let service = Arc::new(AgentConversationService::new(Arc::clone(&store)));
    let mut notifications = service.subscribe();
    let bridge = ClaudeTimelineBridge::new(
        Arc::clone(&service),
        transport.clone(),
        AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
        identity(),
    )
    .unwrap();

    bridge.reconcile().await.unwrap();
    // An open Chat pane learns about the seeded rows without a new turn.
    let notification = notifications.try_recv().unwrap();
    assert_eq!(
        notification.interaction_session_id.as_str(),
        "interaction-claude"
    );
    assert_eq!(
        notification.kinds,
        vec![crate::agent_conversation::AgentConversationNotificationKindV1::Timeline]
    );
    let page = tail(&store).await;
    assert!(!page.binding.history_complete);
    assert_eq!(page.rows.len(), 2);
    assert!(matches!(
        page.rows[0].item.body,
        AgentTimelineItemBodyV1::HistoryBoundary { .. }
    ));
    assert!(matches!(
        &page.rows[1].item.body,
        AgentTimelineItemBodyV1::Message { markdown, .. } if markdown == "the newest answer"
    ));

    // A later attachment of the same Query finds its history released and
    // never seeds the window again.
    let reattached = ClaudeTimelineBridge::new(
        Arc::new(AgentConversationService::new(Arc::clone(&store))),
        transport.clone(),
        AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
        identity(),
    )
    .unwrap();
    reattached.reconcile().await.unwrap();
    assert_eq!(tail(&store).await.rows.len(), 2);
    assert_eq!(
        transport
            .calls()
            .into_iter()
            .map(|(action, _)| action)
            .collect::<Vec<_>>(),
        vec![
            "history_page",
            "ack_history",
            "replay",
            "pending_snapshot",
            "history_page",
            "replay",
            "pending_snapshot",
        ]
    );
}

/// A conversation the provider compacted arrives from its summary behind the
/// compaction boundary. The provider resumes from exactly these rows, so the
/// history commits complete, with the boundary placing the transcript records
/// before it for Chat to page in.
#[tokio::test]
async fn compacted_history_commits_complete_behind_its_compaction_boundary() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture_with_history_state(
        &temp_dir.path().join("domain.sqlite"),
        Some("session-claude-1"),
        false,
    )
    .await;
    let transport = FakeTransport::new(
        Arc::clone(&store),
        [json!({
            "events": [],
            "gap": null,
            "hasMore": false,
            "latestSequence": 0,
            "nextAfterSequence": 0
        })],
        [json!({ "observedThroughSequence": 0, "requests": [] })],
    )
    .with_history(json!({
        "status": "complete",
        "offset": 0,
        "nextOffset": 2,
        "hasMore": false,
        "items": [
            {
                "sourceId": "history-boundary",
                "createdAtMs": 10,
                "providerMessageId": null,
                "body": {
                    "type": "history_boundary",
                    "reason": "provider_conversation_compacted",
                    "requested_after_provider_sequence": 0,
                    "dropped_through_provider_sequence": 4096
                }
            },
            {
                "sourceId": "history-summary:message:0",
                "createdAtMs": 10,
                "providerMessageId": null,
                "body": {
                    "type": "message",
                    "role": "user",
                    "markdown": "This session is being continued from a previous conversation."
                }
            }
        ]
    }));
    let bridge = ClaudeTimelineBridge::new(
        Arc::new(AgentConversationService::new(Arc::clone(&store))),
        transport.clone(),
        AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
        identity(),
    )
    .unwrap();

    bridge.reconcile().await.unwrap();
    let page = tail(&store).await;
    assert!(page.binding.history_complete);
    assert_eq!(page.rows.len(), 2);
    assert!(matches!(
        &page.rows[0].item.body,
        AgentTimelineItemBodyV1::HistoryBoundary {
            reason,
            dropped_through_provider_sequence: 4096,
            ..
        } if reason == dure_app::PROVIDER_COMPACTION_HISTORY_BOUNDARY_V1
    ));
}

/// The host packs a window up to the snapshot byte bound as it encodes it. A
/// started tool call arrives without an output field, so a re-encoding that
/// writes `"output":null` would grow past the bound the host kept.
#[tokio::test]
async fn a_window_packed_to_the_byte_bound_is_measured_as_received() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture_with_history_state(
        &temp_dir.path().join("domain.sqlite"),
        Some("session-claude-1"),
        false,
    )
    .await;
    let tool = |index: usize, padding: &str| {
        json!({
            "sourceId": format!("history-{index:04}:tool-start:0"),
            "createdAtMs": 10,
            "providerMessageId": format!("msg_{index:04}"),
            "body": {
                "type": "tool",
                "tool_call_id": format!("toolu_{index:04}"),
                "name": "Read",
                "state": "running",
                "input": { "path": padding }
            }
        })
    };
    let count = MAX_AGENT_HISTORY_ITEMS_V1;
    let base = serde_json::to_vec(&tool(0, "")).unwrap().len();
    // Leave less room than the omitted `"output":null` fields would take.
    let target = (MAX_HISTORY_BYTES - count * 8) / count;
    let padding = "p".repeat(target - base);
    let items = (0..count)
        .map(|index| tool(index, &padding))
        .collect::<Vec<_>>();
    let received = items
        .iter()
        .map(|item| serde_json::to_vec(item).unwrap().len())
        .sum::<usize>();
    assert!(received <= MAX_HISTORY_BYTES);
    assert!(received + count * ",\"output\":null".len() > MAX_HISTORY_BYTES);
    let transport = FakeTransport::new(
        Arc::clone(&store),
        [json!({
            "events": [],
            "gap": null,
            "hasMore": false,
            "latestSequence": 0,
            "nextAfterSequence": 0
        })],
        [json!({ "observedThroughSequence": 0, "requests": [] })],
    )
    .with_history(json!({
        "status": "complete",
        "offset": 0,
        "nextOffset": count,
        "hasMore": false,
        "items": items
    }));
    let bridge = ClaudeTimelineBridge::new(
        Arc::new(AgentConversationService::new(Arc::clone(&store))),
        transport,
        AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
        identity(),
    )
    .unwrap();

    bridge.reconcile().await.unwrap();
    let page = tail(&store).await;
    assert!(page.binding.history_complete);
    assert!(matches!(
        &page.rows.last().unwrap().item.body,
        AgentTimelineItemBodyV1::Tool { tool_call_id, output: None, .. }
            if tool_call_id == &format!("toolu_{:04}", count - 1)
    ));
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

async fn fixture(path: &std::path::Path) -> Arc<SqliteDomainStore> {
    fixture_with_provider_ref(path, Some("session-claude-1")).await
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

#[tokio::test]
async fn exact_resume_history_is_committed_before_live_evidence_and_only_once() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture_with_history_state(
        &temp_dir.path().join("domain.sqlite"),
        Some("session-claude-1"),
        false,
    )
    .await;
    let transport = FakeTransport::new(
        Arc::clone(&store),
        [
            json!({
                "events": [{
                    "sequence": 1,
                    "kind": "provider_event",
                    "payload": { "type": "system", "subtype": "hook_started" }
                }],
                "gap": null,
                "hasMore": false,
                "latestSequence": 1,
                "nextAfterSequence": 1
            }),
            json!({
                "events": [],
                "gap": null,
                "hasMore": false,
                "latestSequence": 1,
                "nextAfterSequence": 1
            }),
        ],
        [
            json!({ "observedThroughSequence": 1, "requests": [] }),
            json!({ "observedThroughSequence": 1, "requests": [] }),
        ],
    );
    let bridge = ClaudeTimelineBridge::new(
        Arc::new(AgentConversationService::new(Arc::clone(&store))),
        transport.clone(),
        AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
        identity(),
    )
    .unwrap();

    bridge.reconcile().await.unwrap();
    bridge.reconcile().await.unwrap();

    let page = tail(&store).await;
    assert!(page.binding.history_complete);
    assert_eq!(page.rows.len(), 3);
    assert!(matches!(
        &page.rows[0].item.body,
        AgentTimelineItemBodyV1::Message { role, markdown }
            if *role == AgentTimelineMessageRoleV1::User && markdown == "prior question"
    ));
    assert_eq!(
        page.rows[0].item.item_id.as_str(),
        format!(
            "claude-history-{}",
            digest(&("session-claude-1", "history-user-1:message:0")).unwrap()
        )
    );
    assert!(matches!(
        &page.rows[1].item.body,
        AgentTimelineItemBodyV1::Message { role, markdown }
            if *role == AgentTimelineMessageRoleV1::Assistant && markdown == "prior answer"
    ));
    assert!(matches!(
        &page.rows[2].item.body,
        AgentTimelineItemBodyV1::ProviderEvidence { .. }
    ));
    assert_eq!(
        transport
            .calls()
            .into_iter()
            .map(|(action, _)| action)
            .collect::<Vec<_>>(),
        vec![
            "history_page",
            "ack_history",
            "replay",
            "ack",
            "pending_snapshot",
            "replay",
            "pending_snapshot",
            "ack",
        ]
    );
}

#[tokio::test]
async fn committed_history_retries_an_exact_lost_ack_without_reseeding() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture_with_history_state(
        &temp_dir.path().join("domain.sqlite"),
        Some("session-claude-1"),
        false,
    )
    .await;
    let transport = FakeTransport::new(
        Arc::clone(&store),
        [json!({
            "events": [],
            "gap": null,
            "hasMore": false,
            "latestSequence": 0,
            "nextAfterSequence": 0
        })],
        [json!({ "observedThroughSequence": 0, "requests": [] })],
    )
    .fail_history_acks(1);
    let bridge = ClaudeTimelineBridge::new(
        Arc::new(AgentConversationService::new(Arc::clone(&store))),
        transport.clone(),
        AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
        identity(),
    )
    .unwrap();

    assert_eq!(
        bridge.reconcile().await.unwrap_err().reason(),
        "fixture_history_ack_response_lost"
    );
    let committed = tail(&store).await;
    assert!(committed.binding.history_complete);
    assert_eq!(committed.rows.len(), 2);

    bridge.reconcile().await.unwrap();
    let converged = tail(&store).await;
    assert!(converged.binding.history_complete);
    assert_eq!(converged.rows.len(), 2);
    assert_eq!(
        transport
            .calls()
            .into_iter()
            .map(|(action, _)| action)
            .collect::<Vec<_>>(),
        // The lost acknowledgement still released the history: the retry
        // finds nothing left to read and seeds nothing again.
        vec![
            "history_page",
            "ack_history",
            "history_page",
            "replay",
            "pending_snapshot",
        ]
    );
}

#[tokio::test]
async fn provider_session_initialization_establishes_the_durable_resume_reference() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture_with_provider_ref(&temp_dir.path().join("domain.sqlite"), None).await;
    let transport = FakeTransport::new(Arc::clone(&store), [], []);
    let bridge = ClaudeTimelineBridge::new(
        Arc::new(AgentConversationService::new(Arc::clone(&store))),
        transport,
        AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
        identity(),
    )
    .unwrap();

    bridge
        .ingest_pushed(&ClaudeDch1EventFrame {
            identity: identity(),
            event: ClaudeDch1ProviderEvent {
                sequence: 1,
                kind: "provider_session_initialized".into(),
                payload: json!({
                    "apiKeySource": "none",
                    "claudeCodeVersion": "2.1.234",
                    "cwd": "/workspace/claude/.worktrees/agent",
                    "model": "claude-sonnet-4-6",
                    "permissionMode": "default",
                    "providerSessionId": "session-claude-1"
                }),
            },
        })
        .await
        .unwrap();

    let binding = store
        .agent_interaction(&AgentInteractionSessionIdV1::new("interaction-claude").unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        binding.provider_conversation_ref.as_deref(),
        Some("session-claude-1")
    );
    assert_eq!(binding.binding_revision, 2);
}

fn session_ready_rows(page: &dure_app::AgentTimelinePageV1) -> usize {
    page.rows
        .iter()
        .filter(|row| {
            matches!(
                row.item.body,
                AgentTimelineItemBodyV1::Lifecycle {
                    state: AgentTimelineLifecycleStateV1::SessionReady,
                    ..
                }
            )
        })
        .count()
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

/// hebbianai/dure#807: Claude reports `system:init` only after the first
/// input, so a relaunched Query that nothing has written to yet must still
/// read as ready. The Host's `initialized` (the Query is bound and waits for
/// input) starts the session; the later init establishes the resume
/// reference without a second start, which turn projection would read as
/// the runtime under the turn being replaced.
#[tokio::test]
async fn a_bound_query_is_ready_before_its_first_input() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture_with_provider_ref(&temp_dir.path().join("domain.sqlite"), None).await;
    let bridge = bridge_over(&store);

    bridge
        .ingest_pushed(&claude_event(
            1,
            "initialized",
            json!({ "providerSessionId": null }),
        ))
        .await
        .unwrap();
    let bound = tail(&store).await;
    assert_eq!(session_ready_rows(&bound), 1);
    assert!(matches!(
        bound.rows.last().unwrap().item.body,
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::SessionReady,
            detail: None,
        }
    ));

    bridge
        .ingest_pushed(&claude_session_initialized(2))
        .await
        .unwrap();
    assert_eq!(session_ready_rows(&tail(&store).await), 1);
    let binding = store
        .agent_interaction(&AgentInteractionSessionIdV1::new("interaction-claude").unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        binding.provider_conversation_ref.as_deref(),
        Some("session-claude-1")
    );
}

/// A backend before #807 committed a relaunched Query's `initialized` with
/// no start, so the conversation still reads as ended after it. That launch
/// starts its session at Claude's init, once input reaches it.
#[tokio::test]
async fn a_launch_bound_without_a_start_starts_at_its_init() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture_with_provider_ref(&temp_dir.path().join("domain.sqlite"), None).await;
    let exited = AgentTimelineMutationV1::Append {
        item: AgentTimelineItemDraftV1 {
            item_id: AgentTimelineItemIdV1::new("earlier-launch-exited").unwrap(),
            turn_id: None,
            client_message_id: None,
            provider_message_id: None,
            body: AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::SessionExited,
                detail: Some(r#"{"code":143,"signal":null}"#.into()),
            },
            created_at_ms: 1,
        },
    };
    for (sequence, mutations) in [(1, vec![exited]), (2, Vec::new())] {
        store
            .apply_agent_provider_event(&AgentProviderEventCommitV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: AgentInteractionSessionIdV1::new("interaction-claude")
                    .unwrap(),
                event: AgentProviderEventIdentityV1 {
                    runtime: runtime(),
                    sequence,
                },
                source_fingerprint: format!("sha256:older-backend-{sequence}"),
                mutations,
                recorded_at_ms: sequence,
            })
            .await
            .unwrap();
    }
    assert_eq!(session_ready_rows(&tail(&store).await), 0);

    bridge_over(&store)
        .ingest_pushed(&claude_session_initialized(3))
        .await
        .unwrap();
    let started = tail(&store).await;
    assert_eq!(session_ready_rows(&started), 1);
    let lifecycle = started
        .rows
        .iter()
        .filter_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::Lifecycle { state, .. } => Some(state.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        lifecycle,
        [
            AgentTimelineLifecycleStateV1::SessionExited,
            AgentTimelineLifecycleStateV1::SessionReady,
        ]
    );
}

/// The exit status of Claude's process closes the conversation's start: no
/// turn is spent on a process that is gone (#3633). The relaunched Query
/// opens it again as its Host binds it, before anything was written to it.
/// A launch that recorded no start would leave input waiting for a provider
/// that is up.
#[tokio::test]
async fn a_relaunched_query_opens_the_start_its_process_exit_closed() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture(&temp_dir.path().join("domain.sqlite")).await;
    let interaction = AgentInteractionSessionIdV1::new("interaction-claude").unwrap();
    let service = Arc::new(AgentConversationService::new(Arc::clone(&store)));
    let start = |runtime: AgentProviderRuntimeFenceV1| AgentStartTurnIntentV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: interaction.clone(),
        runtime,
        turn_id: dure_app::AgentTurnIdV1::new("turn-1").unwrap(),
        client_message_id: AgentClientMessageIdV1::new("message-1").unwrap(),
        input: "what is left to do?".into(),
        requested_at_ms: 10,
    };
    let no_pending = json!({ "observedThroughSequence": 1, "requests": [] });
    ClaudeTimelineBridge::new(
        Arc::clone(&service),
        FakeTransport::new(Arc::clone(&store), [], [no_pending]),
        interaction.clone(),
        identity(),
    )
    .unwrap()
    .ingest_pushed(&claude_event(
        1,
        "query_exited",
        json!({ "code": 1, "signal": null }),
    ))
    .await
    .unwrap();
    let refused = store
        .record_agent_turn_intent(&start(runtime()), None)
        .await
        .expect_err("a turn started on a Query whose process had ended");
    assert!(
        refused
            .to_string()
            .contains("the provider's process has ended"),
        "{refused}"
    );

    let relaunched = replace_with_second_chat_runtime(&store, &interaction).await;
    ClaudeTimelineBridge::new(
        service,
        FakeTransport::new(Arc::clone(&store), [], []),
        interaction.clone(),
        relaunched.clone(),
    )
    .unwrap()
    .ingest_pushed(&ClaudeDch1EventFrame {
        identity: relaunched.clone(),
        event: ClaudeDch1ProviderEvent {
            sequence: 1,
            kind: "initialized".into(),
            payload: json!({ "providerSessionId": null }),
        },
    })
    .await
    .unwrap();
    store
        .record_agent_turn_intent(
            &start(AgentProviderRuntimeFenceV1 {
                runtime_generation: relaunched.runtime_generation,
                provider_epoch: relaunched.query_epoch,
            }),
            None,
        )
        .await
        .expect("the relaunched Query takes a turn before its first input");
}

/// hebbianai/dure#942: Claude reports `system:init` at the start of every
/// turn, not only the first. A later turn's init is not a new session under
/// that turn: the turn stays active, so a client steers into it, and input
/// queued behind it waits for its end instead of being sent to a busy Query.
#[tokio::test]
async fn a_later_turns_init_keeps_the_turn_running_and_its_queue_waiting() {
    use dure_app::AgentQueuedTurnStore;

    let temp_dir = TempDir::new().unwrap();
    let store = fixture_with_provider_ref(&temp_dir.path().join("domain.sqlite"), None).await;
    let bridge = bridge_over(&store);
    let session = AgentInteractionSessionIdV1::new("interaction-claude").unwrap();
    let intent = |id: &str| AgentStartTurnIntentV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: session.clone(),
        runtime: runtime(),
        turn_id: dure_app::AgentTurnIdV1::new(id).unwrap(),
        client_message_id: AgentClientMessageIdV1::new(id).unwrap(),
        input: format!("input for {id}"),
        requested_at_ms: 10,
    };
    let completed = |sequence, id: &str| {
        claude_event(
            sequence,
            "turn_completed",
            json!({ "clientMessageId": id, "result": null }),
        )
    };
    let active_turn = |page: dure_app::AgentTimelinePageV1| {
        page.active_turn
            .map(|turn| turn.client_message_id.as_str().to_owned())
    };

    bridge
        .ingest_pushed(&claude_event(
            1,
            "initialized",
            json!({ "providerSessionId": null }),
        ))
        .await
        .unwrap();
    store
        .record_agent_turn_intent(&intent("turn-1"), None)
        .await
        .unwrap();
    bridge
        .ingest_pushed(&claude_session_initialized(2))
        .await
        .unwrap();
    bridge.ingest_pushed(&completed(3, "turn-1")).await.unwrap();
    store
        .record_agent_turn_intent(&intent("turn-2"), None)
        .await
        .unwrap();
    bridge
        .ingest_pushed(&claude_session_initialized(4))
        .await
        .unwrap();
    let running = tail(&store).await;
    assert_eq!(session_ready_rows(&running), 1);
    assert_eq!(active_turn(running).as_deref(), Some("turn-2"));

    store
        .enqueue_agent_turn(&intent("turn-3"), None)
        .await
        .unwrap();
    assert!(
        store
            .prepare_queued_agent_turn(&session, &runtime(), 20)
            .await
            .unwrap()
            .is_none(),
        "queued input was claimed while the turn ahead of it ran"
    );
    bridge.ingest_pushed(&completed(5, "turn-2")).await.unwrap();
    let started = store
        .prepare_queued_agent_turn(&session, &runtime(), 30)
        .await
        .unwrap()
        .expect("queued input starts once the turn ahead of it ends");
    assert_eq!(started.intent.client_message_id.as_str(), "turn-3");
    assert_eq!(active_turn(tail(&store).await).as_deref(), Some("turn-3"));
}

/// A turn Claude ran on its own that its limit refused is where the
/// conversation stopped, as a host turn would be: it is the latest failure,
/// with the reset Claude reported, and it ends no turn of the host's, so the
/// next input starts and moves the conversation past it (#2790).
#[tokio::test]
async fn a_turn_claude_ran_on_its_own_is_where_the_conversation_stopped() {
    use dure_app::AgentQueuedTurnStore;

    let temp_dir = TempDir::new().unwrap();
    let store = fixture_with_provider_ref(&temp_dir.path().join("domain.sqlite"), None).await;
    let bridge = bridge_over(&store);
    let session = AgentInteractionSessionIdV1::new("interaction-claude").unwrap();
    let intent = |id: &str| AgentStartTurnIntentV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: session.clone(),
        runtime: runtime(),
        turn_id: dure_app::AgentTurnIdV1::new(id).unwrap(),
        client_message_id: AgentClientMessageIdV1::new(id).unwrap(),
        input: format!("input for {id}"),
        requested_at_ms: 10,
    };
    bridge
        .ingest_pushed(&claude_event(
            1,
            "initialized",
            json!({ "providerSessionId": null }),
        ))
        .await
        .unwrap();
    store
        .record_agent_turn_intent(&intent("turn-1"), None)
        .await
        .unwrap();
    bridge
        .ingest_pushed(&claude_session_initialized(2))
        .await
        .unwrap();
    bridge
        .ingest_pushed(&claude_event(
            3,
            "turn_completed",
            json!({ "clientMessageId": "turn-1", "result": null }),
        ))
        .await
        .unwrap();
    // A reset counts within the provider's longest window from the stop.
    let resets_at_ms = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
        + 60 * 60 * 1000;
    bridge
        .ingest_pushed(&claude_event(
            4,
            "provider_turn_failed",
            json!({ "turnId": "provider-turn-result-1", "reason": "rate_limit", "resetsAtMs": resets_at_ms }),
        ))
        .await
        .unwrap();
    let stopped = tail(&store).await;
    assert_eq!(stopped.active_turn, None);
    let failure = stopped.latest_failure.clone().unwrap();
    assert_eq!(failure.reason, AgentTurnFailureReasonV1::RateLimit);
    assert_eq!(failure.user_input, None);
    assert_eq!(
        store
            .reported_limit_reset(&stopped.binding, &failure)
            .await
            .unwrap(),
        Some(resets_at_ms)
    );

    store
        .enqueue_agent_turn(&intent("turn-2"), None)
        .await
        .unwrap();
    let started = store
        .prepare_queued_agent_turn(&session, &runtime(), 30)
        .await
        .unwrap()
        .expect("the stop ends no turn, so queued input starts");
    assert_eq!(started.intent.client_message_id.as_str(), "turn-2");
    assert_eq!(tail(&store).await.latest_failure, None);
}

/// hebbianai/dure#2836: a background task ended after its turn, and Claude
/// began a turn by itself to work on what it returned. In the order the SDK
/// Host records it, the turn ends, the task reports, Claude's own turn starts
/// and then ends: the conversation reads working until that turn ends, a
/// person's message steers it, and its answer is the conversation's latest.
#[tokio::test]
async fn a_turn_claude_began_by_itself_runs_and_its_answer_is_the_latest() {
    use crate::agent_conversation_outcome::ConversationOutcome;

    let temp_dir = TempDir::new().unwrap();
    let store = fixture_with_provider_ref(&temp_dir.path().join("domain.sqlite"), None).await;
    let bridge = bridge_over(&store);
    let session = AgentInteractionSessionIdV1::new("interaction-claude").unwrap();
    let intent = |turn: &str, id: &str| AgentStartTurnIntentV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: session.clone(),
        runtime: runtime(),
        turn_id: AgentTurnIdV1::new(turn).unwrap(),
        client_message_id: AgentClientMessageIdV1::new(id).unwrap(),
        input: format!("input for {id}"),
        requested_at_ms: 10,
    };
    let answer = |sequence: i64, message: &str, text: &str| {
        [
            claude_event(
                sequence,
                "assistant_delta",
                json!({
                    "blockIndex": 0,
                    "parentToolUseId": null,
                    "providerMessageId": message,
                    "text": text,
                }),
            ),
            claude_event(
                sequence + 1,
                "assistant_message_completed",
                json!({
                    "blockCount": 1,
                    "parentToolUseId": null,
                    "providerMessageId": message,
                    "providerSessionId": "session-claude-1",
                }),
            ),
        ]
    };
    let ended = |sequence: i64, id: &str| {
        claude_event(
            sequence,
            "turn_completed",
            json!({ "clientMessageId": id, "result": null }),
        )
    };
    let reading = async || ConversationOutcome::from_page(&tail(&store).await);

    bridge
        .ingest_pushed(&claude_event(
            1,
            "initialized",
            json!({ "providerSessionId": null }),
        ))
        .await
        .unwrap();
    store
        .record_agent_turn_intent(&intent("turn-1", "turn-1"), None)
        .await
        .unwrap();
    bridge
        .ingest_pushed(&claude_session_initialized(2))
        .await
        .unwrap();
    for event in answer(3, "message-1", "I started the build in the background.") {
        bridge.ingest_pushed(&event).await.unwrap();
    }
    bridge.ingest_pushed(&ended(5, "turn-1")).await.unwrap();
    assert!(!reading().await.activity.working);

    bridge
        .ingest_pushed(&claude_event(
            6,
            "turn_started",
            json!({ "clientMessageId": "provider-turn-1" }),
        ))
        .await
        .unwrap();
    let running = reading().await;
    assert!(
        running.activity.working,
        "Claude works on what the task returned"
    );
    assert_eq!(
        tail(&store)
            .await
            .active_turn
            .map(|turn| turn.client_message_id.as_str().to_owned())
            .as_deref(),
        Some("provider-turn-1")
    );
    assert!(
        store
            .record_agent_turn_intent(&intent("turn-2", "turn-2"), None)
            .await
            .is_err(),
        "a person's message does not start a second turn"
    );
    store
        .record_agent_steer_intent(&intent("provider-turn-1", "turn-2"), None)
        .await
        .expect("a person's message steers Claude's turn");
    for event in answer(7, "message-own", "The build passed.") {
        bridge.ingest_pushed(&event).await.unwrap();
    }
    bridge
        .ingest_pushed(&ended(9, "provider-turn-1"))
        .await
        .unwrap();

    let finished = reading().await;
    assert!(!finished.activity.working);
    assert_eq!(
        finished
            .turn_completed
            .and_then(|turn| turn.final_response)
            .as_deref(),
        Some("The build passed."),
        "a parent hears the answer of the last turn"
    );
}

/// A start the SDK Host names a turn by is that turn's start, under the ID as
/// its turn and its client message, so the turn's end, which names only the
/// client message, ends it.
#[test]
fn a_turn_claude_began_by_itself_starts_under_the_id_the_host_named_it_by() {
    let session = AgentInteractionSessionIdV1::new("interaction-claude-1").unwrap();
    let mapped = |payload: Value| {
        map_event(
            &session,
            &identity(),
            &ClaudeDch1ProviderEvent {
                sequence: 7,
                kind: "turn_started".into(),
                payload,
            },
            1_000,
        )
    };
    let mutations = mapped(json!({ "clientMessageId": "provider-turn-1" }))
        .unwrap()
        .mutations;
    let [AgentTimelineMutationV1::StartTurn { item }] = mutations.as_slice() else {
        panic!("expected one turn start: {mutations:?}");
    };
    assert_eq!(
        item.body,
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::TurnStarted,
            detail: None,
        }
    );
    assert_eq!(
        item.turn_id.as_ref().map(AgentTurnIdV1::as_str),
        Some("provider-turn-1")
    );
    assert_eq!(
        item.client_message_id
            .as_ref()
            .map(AgentClientMessageIdV1::as_str),
        Some("provider-turn-1")
    );
    assert_eq!(
        mapped(json!({})).unwrap_err().reason(),
        "client_message_id_invalid"
    );
}

fn permission() -> Value {
    json!({
        "clientMessageId": "client-claude-1",
        "input": { "path": "/workspace/claude/file.txt" },
        "kind": "permission",
        "requestId": "request-claude-1",
        "toolName": "Read",
        "toolUseId": "tool-use-claude-1"
    })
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

#[tokio::test]
async fn dch1_replay_commits_before_ack_and_reconciles_the_pending_snapshot() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture(&temp_dir.path().join("domain.sqlite")).await;
    let transport = FakeTransport::new(
        Arc::clone(&store),
        [
            json!({
                "events": [
                    {
                        "sequence": 1,
                        "kind": "assistant_delta",
                        "payload": {
                            "blockIndex": 0,
                            "finalFragment": true,
                            "parentToolUseId": null,
                            "providerMessageId": "message-claude-1",
                            "text": "hello from Claude"
                        }
                    },
                    {
                        "sequence": 2,
                        "kind": "assistant_message_completed",
                        "payload": {
                            "blockCount": 1,
                            "parentToolUseId": null,
                            "providerMessageId": "message-claude-1",
                            "providerSessionId": "session-claude-1"
                        }
                    },
                    {
                        "sequence": 3,
                        "kind": "interaction_requested",
                        "payload": permission()
                    }
                ],
                "gap": null,
                "hasMore": false,
                "latestSequence": 3,
                "nextAfterSequence": 3
            }),
            json!({
                "events": [],
                "gap": null,
                "hasMore": false,
                "latestSequence": 3,
                "nextAfterSequence": 3
            }),
        ],
        [
            json!({
                "observedThroughSequence": 3,
                "requests": [permission()]
            }),
            json!({
                "observedThroughSequence": 3,
                "requests": [permission()]
            }),
        ],
    );
    let service = Arc::new(AgentConversationService::new(Arc::clone(&store)));
    let bridge = ClaudeTimelineBridge::new(
        service,
        transport.clone(),
        AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
        identity(),
    )
    .unwrap();

    bridge.reconcile().await.unwrap();
    let page = tail(&store).await;
    assert_eq!(page.rows.len(), 1);
    assert!(matches!(
        page.rows[0].item.body,
        AgentTimelineItemBodyV1::Message { .. }
    ));
    assert_eq!(page.pending_requests.len(), 1);
    assert!(page.live_text.is_empty());
    let acknowledgements = transport
        .calls()
        .into_iter()
        .filter(|(action, _)| action == "ack")
        .map(|(_, payload)| payload["sequence"].as_i64().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(acknowledgements, vec![3]);

    bridge.reconcile().await.unwrap();
    assert_eq!(tail(&store).await.rows.len(), 1);
    assert_eq!(
        transport
            .calls()
            .into_iter()
            .filter(|(action, _)| action == "ack")
            .map(|(_, payload)| payload["sequence"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        vec![3, 3]
    );
}

#[tokio::test]
async fn tool_lifecycle_replay_appends_canonical_snapshots_once() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture(&temp_dir.path().join("domain.sqlite")).await;
    let events = vec![
        json!({
            "sequence": 1,
            "kind": "tool_started",
            "payload": {
                "toolCallId": "tool-use-1",
                "name": "Read",
                "input": { "file_path": "README.md" },
                "providerMessageId": "message-tool-1",
                "parentToolUseId": null
            }
        }),
        json!({
            "sequence": 2,
            "kind": "tool_result",
            "payload": {
                "toolCallId": "tool-use-1",
                "name": "Read",
                "input": null,
                "output": "contents",
                "isError": false,
                "providerMessageId": "message-tool-1",
                "parentToolUseId": null
            }
        }),
        json!({
            "sequence": 3,
            "kind": "tool_started",
            "payload": {
                "toolCallId": "tool-use-2",
                "name": "Bash",
                "input": { "command": "false" },
                "providerMessageId": "message-tool-2",
                "parentToolUseId": null
            }
        }),
        json!({
            "sequence": 4,
            "kind": "tool_result",
            "payload": {
                "toolCallId": "tool-use-2",
                "name": "Bash",
                "input": { "command": "false" },
                "output": { "exitCode": 1 },
                "isError": true,
                "providerMessageId": "message-tool-2",
                "parentToolUseId": null
            }
        }),
    ];
    let transport = FakeTransport::new(
        Arc::clone(&store),
        [
            json!({
                "events": events,
                "gap": null,
                "hasMore": false,
                "latestSequence": 4,
                "nextAfterSequence": 4
            }),
            json!({
                "events": [],
                "gap": null,
                "hasMore": false,
                "latestSequence": 4,
                "nextAfterSequence": 4
            }),
        ],
        [
            json!({ "observedThroughSequence": 4, "requests": [] }),
            json!({ "observedThroughSequence": 4, "requests": [] }),
        ],
    );
    let bridge = ClaudeTimelineBridge::new(
        Arc::new(AgentConversationService::new(Arc::clone(&store))),
        transport.clone(),
        AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
        identity(),
    )
    .unwrap();

    bridge.reconcile().await.unwrap();
    bridge.reconcile().await.unwrap();

    let page = tail(&store).await;
    assert_eq!(page.rows.len(), 4);
    let states = page
        .rows
        .iter()
        .map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::Tool { state, .. } => state.clone(),
            body => panic!("expected canonical tool snapshot, got {body:?}"),
        })
        .collect::<Vec<_>>();
    assert_eq!(
        states,
        vec![
            AgentTimelineToolStateV1::Running,
            AgentTimelineToolStateV1::Completed,
            AgentTimelineToolStateV1::Running,
            AgentTimelineToolStateV1::Failed,
        ]
    );
    // Each input is kept once: on the started row when the result does not
    // repeat it, and otherwise on the result's.
    let inputs = page
        .rows
        .iter()
        .map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::Tool { input, .. } => input.clone(),
            body => panic!("expected canonical tool snapshot, got {body:?}"),
        })
        .collect::<Vec<_>>();
    assert_eq!(
        inputs,
        [
            Some(json!({ "file_path": "README.md" })),
            None,
            None,
            Some(json!({ "command": "false" })),
        ]
    );
    assert!(matches!(
        &page.rows[1].item.body,
        AgentTimelineItemBodyV1::Tool {
            tool_call_id,
            name,
            input: None,
            output: Some(output),
            ..
        } if tool_call_id == "tool-use-1"
            && name == "Read"
            && output == "contents"
    ));
    assert_eq!(
        transport
            .calls()
            .into_iter()
            .filter(|(action, _)| action == "ack")
            .map(|(_, payload)| payload["sequence"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        vec![4, 4]
    );
}

#[tokio::test]
async fn pending_snapshot_cursor_catches_up_before_replacing_the_durable_projection() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture(&temp_dir.path().join("domain.sqlite")).await;
    let transport = FakeTransport::new(
        Arc::clone(&store),
        [
            json!({
                "events": [{
                    "sequence": 1,
                    "kind": "interaction_requested",
                    "payload": permission()
                }],
                "gap": null,
                "hasMore": false,
                "latestSequence": 1,
                "nextAfterSequence": 1
            }),
            json!({
                "events": [{
                    "sequence": 2,
                    "kind": "interaction_resolved",
                    "payload": {
                        "clientMessageId": "client-claude-1",
                        "kind": "permission",
                        "outcome": "allow",
                        "requestId": "request-claude-1"
                    }
                }],
                "gap": null,
                "hasMore": false,
                "latestSequence": 2,
                "nextAfterSequence": 2
            }),
        ],
        [
            json!({
                "observedThroughSequence": 2,
                "requests": []
            }),
            json!({
                "observedThroughSequence": 2,
                "requests": []
            }),
        ],
    );
    let bridge = ClaudeTimelineBridge::new(
        Arc::new(AgentConversationService::new(Arc::clone(&store))),
        transport.clone(),
        AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
        identity(),
    )
    .unwrap();

    bridge.reconcile().await.unwrap();
    assert!(tail(&store).await.pending_requests.is_empty());
    assert_eq!(
        transport
            .calls()
            .into_iter()
            .filter(|(action, _)| action == "ack")
            .map(|(_, payload)| payload["sequence"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        vec![1, 2]
    );
}

#[tokio::test]
async fn pushed_terminal_event_converges_pending_before_releasing_the_query_record() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture(&temp_dir.path().join("domain.sqlite")).await;
    let transport = FakeTransport::new(
        Arc::clone(&store),
        [],
        [json!({
            "observedThroughSequence": 1,
            "requests": []
        })],
    );
    let bridge = ClaudeTimelineBridge::new(
        Arc::new(AgentConversationService::new(Arc::clone(&store))),
        transport.clone(),
        AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
        identity(),
    )
    .unwrap();
    let consumed = bridge
        .ingest_pushed(&ClaudeDch1EventFrame {
            identity: identity(),
            event: ClaudeDch1ProviderEvent {
                sequence: 1,
                kind: "query_exited".into(),
                payload: json!({ "reason": "relay_transport_error" }),
            },
        })
        .await
        .unwrap();

    assert!(consumed);
    assert!(matches!(
        tail(&store).await.rows[0].item.body,
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::SessionExited,
            ..
        }
    ));
    assert_eq!(
        transport
            .calls()
            .into_iter()
            .filter_map(|(action, _)| {
                matches!(action.as_str(), "pending_snapshot" | "ack").then_some(action)
            })
            .collect::<Vec<_>>(),
        vec!["pending_snapshot", "ack"]
    );
}

/// A close Dure asked for, at a switch or an idle stop, ends the session
/// cleanly, whatever status Claude Code exited with on it; an end Dure did
/// not ask for keeps its status (#2790).
#[tokio::test]
async fn a_close_dure_asked_for_ends_the_session_cleanly() {
    for (payload, detail) in [
        (json!({ "reason": "closed" }), None),
        (
            json!({ "code": 1, "signal": null }),
            Some(r#"{"code":1,"signal":null}"#),
        ),
    ] {
        let temp_dir = TempDir::new().unwrap();
        let store = fixture(&temp_dir.path().join("domain.sqlite")).await;
        let transport = FakeTransport::new(
            Arc::clone(&store),
            [],
            [json!({
                "observedThroughSequence": 1,
                "requests": []
            })],
        );
        let bridge = ClaudeTimelineBridge::new(
            Arc::new(AgentConversationService::new(Arc::clone(&store))),
            transport,
            AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
            identity(),
        )
        .unwrap();
        bridge
            .ingest_pushed(&ClaudeDch1EventFrame {
                identity: identity(),
                event: ClaudeDch1ProviderEvent {
                    sequence: 1,
                    kind: "query_exited".into(),
                    payload,
                },
            })
            .await
            .unwrap();
        assert_eq!(
            tail(&store).await.rows[0].item.body,
            AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::SessionExited,
                detail: detail.map(str::to_owned),
            }
        );
    }
}

#[tokio::test]
async fn dch1_gap_is_explicit_and_the_first_retained_event_follows_it() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture(&temp_dir.path().join("domain.sqlite")).await;
    let transport = FakeTransport::new(
        Arc::clone(&store),
        [
            json!({
                "events": [{
                    "sequence": 3,
                    "kind": "query_exited",
                    "payload": { "reason": "relay_transport_error" }
                }],
                "gap": {
                    "requestedAfter": 0,
                    "droppedThrough": 2
                },
                "hasMore": false,
                "latestSequence": 3,
                "nextAfterSequence": 3
            }),
            json!({
                "events": [],
                "gap": null,
                "hasMore": false,
                "latestSequence": 3,
                "nextAfterSequence": 3
            }),
        ],
        [
            json!({
                "observedThroughSequence": 3,
                "requests": []
            }),
            json!({
                "observedThroughSequence": 3,
                "requests": []
            }),
        ],
    );
    let bridge = ClaudeTimelineBridge::new(
        Arc::new(AgentConversationService::new(Arc::clone(&store))),
        transport.clone(),
        AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
        identity(),
    )
    .unwrap();
    bridge.reconcile().await.unwrap();
    let page = tail(&store).await;
    assert!(!page.binding.history_complete);
    assert_eq!(page.rows.len(), 2);
    assert!(matches!(
        page.rows[0].item.body,
        AgentTimelineItemBodyV1::HistoryBoundary { .. }
    ));
    assert!(matches!(
        page.rows[1].item.body,
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::SessionExited,
            ..
        }
    ));
    assert_eq!(
        transport
            .calls()
            .into_iter()
            .filter(|(action, _)| action == "ack")
            .map(|(_, payload)| payload["sequence"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        vec![3]
    );
    assert_eq!(
        transport
            .calls()
            .into_iter()
            .filter_map(|(action, _)| {
                matches!(action.as_str(), "pending_snapshot" | "ack").then_some(action)
            })
            .collect::<Vec<_>>(),
        vec!["pending_snapshot", "ack"]
    );

    let fresh_bridge = ClaudeTimelineBridge::new(
        Arc::new(AgentConversationService::new(Arc::clone(&store))),
        transport.clone(),
        AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
        identity(),
    )
    .unwrap();
    fresh_bridge.reconcile().await.unwrap();
    let reopened = tail(&store).await;
    assert!(!reopened.binding.history_complete);
    assert_eq!(reopened.rows, page.rows);
    // The fresh attachment finds the Query's history already released.
    assert_eq!(
        transport
            .calls()
            .into_iter()
            .filter(|(action, _)| action == "ack_history")
            .count(),
        1
    );
}

fn history_message(source_id: &str, provider_message_id: Option<&str>, role: &str) -> Value {
    json!({
        "sourceId": source_id,
        "createdAtMs": 10,
        "providerMessageId": provider_message_id,
        "body": { "type": "message", "role": role, "markdown": format!("{role} {source_id}") }
    })
}

fn history_snapshot(items: Vec<Value>) -> Value {
    json!({
        "status": "complete",
        "offset": 0,
        "nextOffset": items.len(),
        "hasMore": false,
        "items": items,
    })
}

fn empty_replay() -> Value {
    json!({
        "events": [],
        "gap": null,
        "hasMore": false,
        "latestSequence": 0,
        "nextAfterSequence": 0
    })
}

fn no_pending() -> Value {
    json!({ "observedThroughSequence": 0, "requests": [] })
}

fn markdown(page: &dure_app::AgentTimelinePageV1) -> Vec<String> {
    page.rows
        .iter()
        .filter_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::Message { markdown, .. } => Some(markdown.clone()),
            _ => None,
        })
        .collect()
}

/// An Agent moved into Chat, back to its Terminal, and into Chat again. The
/// second Chat session shows the turns made in the Terminal between the two,
/// after the first session's own turn and before anything it sends, each once.
#[tokio::test]
async fn a_second_chat_session_continues_with_the_terminal_turns_between() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture_with_history_state(
        &temp_dir.path().join("domain.sqlite"),
        Some("session-claude-1"),
        false,
    )
    .await;
    let interaction = AgentInteractionSessionIdV1::new("interaction-claude").unwrap();
    let service = Arc::new(AgentConversationService::new(Arc::clone(&store)));

    // The first Chat session seeds the history from before it.
    let first = FakeTransport::new(Arc::clone(&store), [empty_replay()], [no_pending()])
        .with_history(history_snapshot(vec![
            history_message("terminal-1", None, "user"),
            history_message("terminal-2", Some("msg_terminal_2"), "assistant"),
        ]));
    ClaudeTimelineBridge::new(Arc::clone(&service), first, interaction.clone(), identity())
        .unwrap()
        .reconcile()
        .await
        .unwrap();
    // ...and records its own turn live.
    let live =
        |id: &str, role, provider_message_id: Option<&str>| AgentTimelineMutationV1::Append {
            item: AgentTimelineItemDraftV1 {
                item_id: AgentTimelineItemIdV1::new(id).unwrap(),
                turn_id: None,
                client_message_id: None,
                provider_message_id: provider_message_id
                    .map(|id| AgentProviderMessageIdV1::new(id).unwrap()),
                body: AgentTimelineItemBodyV1::Message {
                    role,
                    markdown: format!("live {id}"),
                },
                created_at_ms: 20,
            },
        };
    store
        .apply_agent_provider_event(&AgentProviderEventCommitV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: interaction.clone(),
            event: AgentProviderEventIdentityV1 {
                runtime: runtime(),
                sequence: 1,
            },
            source_fingerprint: "chat-turn".into(),
            mutations: vec![
                live("chat-user", AgentTimelineMessageRoleV1::User, None),
                live(
                    "chat-answer",
                    AgentTimelineMessageRoleV1::Assistant,
                    Some("msg_chat"),
                ),
            ],
            recorded_at_ms: 20,
        })
        .await
        .unwrap();

    // The Terminal runs, then a new Chat runtime replaces the stopped one.
    let second_identity = replace_with_second_chat_runtime(&store, &interaction).await;

    // The provider's history now holds all of it, the Terminal turn last.
    let second = FakeTransport::new(Arc::clone(&store), [empty_replay()], [no_pending()])
        .with_history(history_snapshot(vec![
            history_message("terminal-1", None, "user"),
            history_message("terminal-2", Some("msg_terminal_2"), "assistant"),
            history_message("chat-1", None, "user"),
            history_message("chat-2", Some("msg_chat"), "assistant"),
            history_message("terminal-3", None, "user"),
            history_message("terminal-4", Some("msg_terminal_4"), "assistant"),
        ]));
    let expected = [
        "user terminal-1",
        "assistant terminal-2",
        "live chat-user",
        "live chat-answer",
        "user terminal-3",
        "assistant terminal-4",
    ];
    ClaudeTimelineBridge::new(
        Arc::clone(&service),
        second.clone(),
        interaction.clone(),
        second_identity.clone(),
    )
    .unwrap()
    .reconcile()
    .await
    .unwrap();
    let page = tail(&store).await;
    assert_eq!(markdown(&page), expected);
    assert!(page.binding.history_complete);

    // A later attachment of the same Query finds its history released and
    // changes nothing.
    second
        .state
        .lock()
        .unwrap()
        .replay
        .push_back(empty_replay());
    second.state.lock().unwrap().pending.push_back(no_pending());
    ClaudeTimelineBridge::new(
        Arc::clone(&service),
        second.clone(),
        interaction,
        second_identity,
    )
    .unwrap()
    .reconcile()
    .await
    .unwrap();
    assert_eq!(markdown(&tail(&store).await), expected);
    assert_eq!(
        second
            .calls()
            .into_iter()
            .map(|(action, _)| action)
            .collect::<Vec<_>>(),
        vec![
            "history_page",
            "ack_history",
            "replay",
            "pending_snapshot",
            "history_page",
            "replay",
            "pending_snapshot",
        ]
    );
}

/// An Agent moved into Chat, then worked in its Terminal longer than the
/// newest history window holds, and moved into Chat again. The second Chat
/// session follows the first one's rows behind a gap placed where those rows
/// end in the transcript and where its window starts, so the Terminal turns
/// between them page into the gap, each once.
#[tokio::test]
async fn a_second_chat_session_after_a_long_terminal_places_the_gap_between_them() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture_with_history_state(
        &temp_dir.path().join("domain.sqlite"),
        Some("session-claude-1"),
        false,
    )
    .await;
    let interaction = AgentInteractionSessionIdV1::new("interaction-claude").unwrap();
    let service = Arc::new(AgentConversationService::new(Arc::clone(&store)));
    let first = FakeTransport::new(Arc::clone(&store), [empty_replay()], [no_pending()])
        .with_history(history_snapshot(vec![
            history_message("terminal-1", Some("uuid-terminal-1"), "user"),
            history_message("terminal-2", Some("msg_terminal_2"), "assistant"),
        ]));
    ClaudeTimelineBridge::new(Arc::clone(&service), first, interaction.clone(), identity())
        .unwrap()
        .reconcile()
        .await
        .unwrap();

    // The provider's transcript: the history Chat seeded, the turn the first
    // Chat session answered in two records, then the Terminal's turns.
    let home = temp_dir.path().join("claude-home");
    let project = home.join("projects").join("-workspace-claude");
    std::fs::create_dir_all(&project).unwrap();
    let records = [
        json!({"type":"user","uuid":"uuid-terminal-1",
            "message":{"role":"user","content":"terminal question"}}),
        json!({"type":"assistant","uuid":"record-2",
            "message":{"id":"msg_terminal_2","role":"assistant",
                "content":[{"type":"text","text":"terminal answer"}]}}),
        json!({"type":"user","uuid":"uuid-chat",
            "message":{"role":"user","content":"chat question"}}),
        json!({"type":"assistant","uuid":"record-4",
            "message":{"id":"msg_chat","role":"assistant",
                "content":[{"type":"thinking","thinking":"weighing it"}]}}),
        json!({"type":"assistant","uuid":"record-5",
            "message":{"id":"msg_chat","role":"assistant",
                "content":[{"type":"text","text":"chat answer"}]}}),
        json!({"type":"system","uuid":"record-6","subtype":"turn_duration"}),
        json!({"type":"user","uuid":"uuid-terminal-3",
            "message":{"role":"user","content":"long terminal question"}}),
        json!({"type":"assistant","uuid":"record-8",
            "message":{"id":"msg_terminal_4","role":"assistant",
                "content":[{"type":"text","text":"long terminal answer"}]}}),
        json!({"type":"user","uuid":"uuid-terminal-5",
            "message":{"role":"user","content":"newest question"}}),
        json!({"type":"assistant","uuid":"record-10",
            "message":{"id":"msg_terminal_6","role":"assistant",
                "content":[{"type":"text","text":"newest answer"}]}}),
    ];
    let mut transcript = String::new();
    let mut starts = Vec::new();
    for record in records {
        starts.push(transcript.len() as i64);
        transcript.push_str(&format!("{record}\n"));
    }
    std::fs::write(project.join("session-claude-1.jsonl"), &transcript).unwrap();
    let (held_end, window_start) = (starts[5], starts[8]);

    // The first Chat session's own turn, recorded live.
    let live =
        |id: &str, role, provider_message_id: Option<&str>| AgentTimelineMutationV1::Append {
            item: AgentTimelineItemDraftV1 {
                item_id: AgentTimelineItemIdV1::new(id).unwrap(),
                turn_id: None,
                client_message_id: None,
                provider_message_id: provider_message_id
                    .map(|id| AgentProviderMessageIdV1::new(id).unwrap()),
                body: AgentTimelineItemBodyV1::Message {
                    role,
                    markdown: format!("live {id}"),
                },
                created_at_ms: 20,
            },
        };
    store
        .apply_agent_provider_event(&AgentProviderEventCommitV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: interaction.clone(),
            event: AgentProviderEventIdentityV1 {
                runtime: runtime(),
                sequence: 1,
            },
            source_fingerprint: "chat-turn".into(),
            mutations: vec![
                live(
                    "chat-user",
                    AgentTimelineMessageRoleV1::User,
                    Some("uuid-chat"),
                ),
                live(
                    "chat-answer",
                    AgentTimelineMessageRoleV1::Assistant,
                    Some("msg_chat"),
                ),
            ],
            recorded_at_ms: 20,
        })
        .await
        .unwrap();

    // The second Chat session's history is the newest window only.
    let second_identity = replace_with_second_chat_runtime(&store, &interaction).await;
    let second = FakeTransport::new(Arc::clone(&store), [empty_replay()], [no_pending()])
        .with_history(history_snapshot(vec![
            json!({
                "sourceId": "history-boundary",
                "createdAtMs": 10,
                "providerMessageId": null,
                "body": {
                    "type": "history_boundary",
                    "reason": "provider_transcript_window",
                    "requested_after_provider_sequence": 0,
                    "dropped_through_provider_sequence": window_start
                }
            }),
            history_message("terminal-5", Some("uuid-terminal-5"), "user"),
            history_message("terminal-6", Some("msg_terminal_6"), "assistant"),
        ]));
    ClaudeTimelineBridge::new(
        Arc::clone(&service),
        second,
        interaction.clone(),
        second_identity,
    )
    .unwrap()
    .with_transcript_home(Some(home.clone()))
    .reconcile()
    .await
    .unwrap();

    let page = tail(&store).await;
    let gap = page
        .rows
        .iter()
        .position(|row| {
            matches!(
                row.item.body,
                AgentTimelineItemBodyV1::HistoryBoundary { .. }
            )
        })
        .unwrap();
    assert_eq!(
        page.rows[gap].item.body,
        AgentTimelineItemBodyV1::HistoryBoundary {
            reason: dure_app::PROVIDER_TRANSCRIPT_GAP_HISTORY_BOUNDARY_V1.into(),
            requested_after_provider_sequence: held_end,
            dropped_through_provider_sequence: window_start,
        }
    );
    assert_eq!(
        markdown(&page),
        [
            "user terminal-1",
            "assistant terminal-2",
            "live chat-user",
            "live chat-answer",
            "user terminal-5",
            "assistant terminal-6",
        ]
    );
    assert!(!page.binding.history_complete);

    // The page a view reads into the gap holds the Terminal turn between.
    let between = dure_provider_profile::transcript::read_roots_activity_page(
        &dure_provider_profile::transcript::TranscriptRoots::in_state_directory(&home),
        "claude",
        "session-claude-1",
        window_start as u64,
        held_end as u64,
    )
    .unwrap();
    assert_eq!(between.older_cursor, None);
    assert_eq!(
        between
            .transcript
            .entries
            .iter()
            .map(|entry| entry.text.as_str())
            .collect::<Vec<_>>(),
        ["long terminal question", "long terminal answer"]
    );
}

/// A new Chat runtime replaces the stopped first one, as a second move into
/// Chat does after the Agent ran in its Terminal. It keeps the interaction
/// binding and its timeline.
async fn replace_with_second_chat_runtime(
    store: &SqliteDomainStore,
    interaction: &AgentInteractionSessionIdV1,
) -> ClaudeDch1QueryIdentity {
    let current = store.agent_interaction(interaction).await.unwrap().unwrap();
    replace_with_chat_runtime_resuming(store, interaction, current.provider_conversation_ref).await
}

/// Replaces the stopped Chat runtime with one that resumes `conversation`.
async fn replace_with_chat_runtime_resuming(
    store: &SqliteDomainStore,
    interaction: &AgentInteractionSessionIdV1,
    conversation: Option<String>,
) -> ClaudeDch1QueryIdentity {
    let current = store.agent_interaction(interaction).await.unwrap().unwrap();
    let second_identity = ClaudeDch1QueryIdentity {
        runtime_generation: "runtime-claude-2".into(),
        query_epoch: "query-claude-2".into(),
        relay_id: "relay-claude-2".into(),
    };
    store
        .replace_agent_interaction_runtime(&dure_app::AgentRuntimeReplacementV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: interaction.clone(),
            expected_binding_revision: current.binding_revision,
            source: runtime(),
            source_execution_profile: current.execution_profile.clone(),
            target: AgentProviderRuntimeFenceV1 {
                runtime_generation: second_identity.runtime_generation.clone(),
                provider_epoch: second_identity.query_epoch.clone(),
            },
            target_execution_profile: current.execution_profile.clone(),
            provider_conversation_ref: conversation,
            replaced_at_ms: 30,
            target_provider_id: None,
        })
        .await
        .unwrap();
    second_identity
}

/// An Agent moved into Chat, back to its Terminal, ran `/clear` there, and
/// moved into Chat again. The second Chat session resumes the conversation
/// `/clear` started and shows its history, as the Terminal does, instead of
/// appending it to the cleared conversation's rows behind a gap.
#[tokio::test]
async fn a_chat_after_clear_in_the_terminal_shows_the_conversation_clear_started() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture_with_history_state(
        &temp_dir.path().join("domain.sqlite"),
        Some("session-claude-1"),
        false,
    )
    .await;
    let interaction = AgentInteractionSessionIdV1::new("interaction-claude").unwrap();
    let service = Arc::new(AgentConversationService::new(Arc::clone(&store)));
    let first = FakeTransport::new(Arc::clone(&store), [empty_replay()], [no_pending()])
        .with_history(history_snapshot(vec![
            history_message("before-1", None, "user"),
            history_message("before-2", Some("msg_before_2"), "assistant"),
        ]));
    ClaudeTimelineBridge::new(Arc::clone(&service), first, interaction.clone(), identity())
        .unwrap()
        .reconcile()
        .await
        .unwrap();
    let cleared = tail(&store).await;
    assert_eq!(markdown(&cleared), ["user before-1", "assistant before-2"]);

    let second_identity = replace_with_chat_runtime_resuming(
        &store,
        &interaction,
        Some("session-claude-after-clear".into()),
    )
    .await;
    let second = FakeTransport::new(Arc::clone(&store), [empty_replay()], [no_pending()])
        .with_history(history_snapshot(vec![
            history_message("after-1", None, "user"),
            history_message("after-2", Some("msg_after_2"), "assistant"),
        ]));
    ClaudeTimelineBridge::new(
        Arc::clone(&service),
        second,
        interaction.clone(),
        second_identity,
    )
    .unwrap()
    .reconcile()
    .await
    .unwrap();

    let page = tail(&store).await;
    assert_eq!(markdown(&page), ["user after-1", "assistant after-2"]);
    assert!(
        !page.rows.iter().any(|row| matches!(
            row.item.body,
            AgentTimelineItemBodyV1::HistoryBoundary { .. }
        )),
        "the new conversation's history is whole, not a gap after the old one",
    );
    assert!(page.binding.history_complete);
    assert_eq!(
        page.binding.provider_conversation_ref.as_deref(),
        Some("session-claude-after-clear")
    );
    assert_ne!(page.binding.timeline_epoch, cleared.binding.timeline_epoch);
    // A Chat surface still reading the cleared conversation reloads.
    let AgentTimelineReadV1::Reset { reason, .. } = store
        .read_agent_timeline(&AgentTimelineReadRequestV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: interaction,
            direction: AgentTimelineReadDirectionV1::After,
            cursor: Some(cleared.final_cursor.clone()),
            limit: 128,
        })
        .await
        .unwrap()
    else {
        panic!("a cursor in the cleared conversation's timeline must reset");
    };
    assert_eq!(reason, "stale_cursor");
}

/// A Chat prompt that got no reply before the Agent moved back to its
/// Terminal, for example one interrupted before any output, shows once after
/// the next move into Chat. The provider recorded it under the id the driver
/// sent it with, and the timeline holds that id from the driver's report, so
/// the history after the prompt is all that is appended.
#[tokio::test]
async fn an_unanswered_chat_prompt_shows_once_after_a_terminal_round_trip() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture_with_history_state(
        &temp_dir.path().join("domain.sqlite"),
        Some("session-claude-1"),
        false,
    )
    .await;
    let interaction = AgentInteractionSessionIdV1::new("interaction-claude").unwrap();
    let service = Arc::new(AgentConversationService::new(Arc::clone(&store)));

    // The first Chat session seeds the history from before it...
    let first = FakeTransport::new(
        Arc::clone(&store),
        [
            empty_replay(),
            json!({
                "events": [
                    {
                        "sequence": 1,
                        "kind": "user_message_accepted",
                        "payload": { "clientMessageId": "client-claude-1" }
                    },
                    {
                        "sequence": 2,
                        "kind": "provider_user_message",
                        "payload": {
                            "clientMessageId": "client-claude-1",
                            "providerMessageId": "prompt-chat-1"
                        }
                    },
                    {
                        "sequence": 3,
                        "kind": "turn_failed",
                        "payload": { "clientMessageId": "client-claude-1" }
                    }
                ],
                "gap": null,
                "hasMore": false,
                "latestSequence": 3,
                "nextAfterSequence": 3
            }),
        ],
        [
            no_pending(),
            json!({ "observedThroughSequence": 3, "requests": [] }),
        ],
    )
    .with_history(history_snapshot(vec![
        history_message("terminal-1", Some("prompt-terminal-1"), "user"),
        history_message("terminal-2", Some("msg_terminal_2"), "assistant"),
    ]));
    let first_bridge = ClaudeTimelineBridge::new(
        Arc::clone(&service),
        first.clone(),
        interaction.clone(),
        identity(),
    )
    .unwrap();
    first_bridge.reconcile().await.unwrap();
    // ...and sends a prompt that ends before any reply.
    service
        .start_turn(
            &first_bridge,
            &AgentStartTurnIntentV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: interaction.clone(),
                runtime: runtime(),
                turn_id: dure_app::AgentTurnIdV1::new("turn-chat-1").unwrap(),
                client_message_id: AgentClientMessageIdV1::new("client-claude-1").unwrap(),
                input: "chat question".into(),
                requested_at_ms: 20,
            },
            None,
        )
        .await
        .unwrap();
    first_bridge.reconcile().await.unwrap();
    let prompt_record = tail(&store)
        .await
        .rows
        .into_iter()
        .find(|row| {
            matches!(
                &row.item.body,
                AgentTimelineItemBodyV1::ProviderEvidence { kind, .. }
                    if kind == "provider_user_message"
            )
        })
        .expect("the driver's report of the prompt is kept");
    assert_eq!(
        prompt_record
            .item
            .provider_message_id
            .as_ref()
            .map(AgentProviderMessageIdV1::as_str),
        Some("prompt-chat-1")
    );
    assert_eq!(
        prompt_record
            .item
            .client_message_id
            .as_ref()
            .map(AgentClientMessageIdV1::as_str),
        Some("client-claude-1")
    );

    // The Terminal continues the conversation, then the Agent moves into
    // Chat again. The provider's history holds the unanswered prompt before
    // the Terminal's turn.
    let second_identity = replace_with_second_chat_runtime(&store, &interaction).await;
    let second = FakeTransport::new(Arc::clone(&store), [empty_replay()], [no_pending()])
        .with_history(history_snapshot(vec![
            history_message("terminal-1", Some("prompt-terminal-1"), "user"),
            history_message("terminal-2", Some("msg_terminal_2"), "assistant"),
            history_message("chat-1", Some("prompt-chat-1"), "user"),
            history_message("terminal-3", Some("prompt-terminal-3"), "user"),
            history_message("terminal-4", Some("msg_terminal_4"), "assistant"),
        ]));
    ClaudeTimelineBridge::new(Arc::clone(&service), second, interaction, second_identity)
        .unwrap()
        .reconcile()
        .await
        .unwrap();

    let page = tail(&store).await;
    assert_eq!(
        markdown(&page),
        [
            "user terminal-1",
            "assistant terminal-2",
            "chat question",
            "user terminal-3",
            "assistant terminal-4",
        ]
    );
    assert!(page.binding.history_complete);
}

/// A compaction is one evidence row of its own kind, in the turn it ran in;
/// a summary the driver could not read is refused, not kept as something else.
#[test]
fn a_compaction_is_its_summary_in_the_turn_it_ran_in() {
    let session = AgentInteractionSessionIdV1::new("interaction-claude-1").unwrap();
    let compacted = |payload: Value| {
        map_event(
            &session,
            &identity(),
            &ClaudeDch1ProviderEvent {
                sequence: 9,
                kind: "conversation_summary".into(),
                payload,
            },
            1_000,
        )
        .map(|commit| commit.mutations)
    };
    let summary = json!({"markdown": "Summary:\n1. Fix the menu", "trigger": "manual",
        "command": "/compact keep the tests"});
    let mutations =
        compacted(json!({"clientMessageId": "client-claude-1", "summary": summary})).unwrap();
    let [AgentTimelineMutationV1::Append { item }] = mutations.as_slice() else {
        panic!("expected one row: {mutations:?}");
    };
    assert_eq!(
        item.body,
        AgentTimelineItemBodyV1::ProviderEvidence {
            namespace: "provider.claude".into(),
            kind: dure_app::AGENT_CONVERSATION_SUMMARY_EVIDENCE_KIND_V1.into(),
            value: summary,
        }
    );
    assert_eq!(
        item.client_message_id.as_ref().map(|id| id.as_str()),
        Some("client-claude-1")
    );
    let outside = compacted(json!({"clientMessageId": null, "summary": {"markdown": ""}})).unwrap();
    let [AgentTimelineMutationV1::Append { item }] = outside.as_slice() else {
        panic!("expected one row: {outside:?}");
    };
    assert_eq!(item.client_message_id, None);
    for payload in [
        json!({"summary": {"markdown": "x", "trigger": "sometimes"}}),
        json!({"summary": {"text": "x"}}),
        json!({"clientMessageId": 7, "summary": {"markdown": "x"}}),
    ] {
        assert_eq!(
            compacted(payload).unwrap_err().reason(),
            "conversation_summary_invalid"
        );
    }
}

#[test]
fn a_reported_reset_stays_with_the_failed_turn_before_its_failure() {
    let session = AgentInteractionSessionIdV1::new("interaction-claude-1").unwrap();
    let failed = |payload: Value| {
        map_event(
            &session,
            &identity(),
            &ClaudeDch1ProviderEvent {
                sequence: 7,
                kind: "turn_failed".into(),
                payload,
            },
            1_000,
        )
        .unwrap()
        .mutations
    };
    let mutations = failed(json!({
        "clientMessageId": "client-claude-1",
        "reason": "usage_limit",
        "resetsAtMs": 1_800_000_000_000_i64,
    }));
    let [
        AgentTimelineMutationV1::Append { item: evidence },
        AgentTimelineMutationV1::Append { item: terminal },
    ] = mutations.as_slice()
    else {
        panic!("expected evidence then the failure: {mutations:?}");
    };
    assert_eq!(
        evidence.body,
        AgentTimelineItemBodyV1::ProviderEvidence {
            namespace: "provider.claude".into(),
            kind: dure_app::AGENT_USAGE_LIMIT_RESET_EVIDENCE_KIND_V1.into(),
            value: json!({ "resetsAtMs": 1_800_000_000_000_i64 }),
        }
    );
    assert_eq!(evidence.client_message_id, terminal.client_message_id);
    assert_eq!(
        terminal.body,
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::TurnFailed,
            detail: Some("usage_limit".into()),
        }
    );
    // Without a reported reset the failure is all the turn records.
    assert_eq!(
        failed(json!({ "clientMessageId": "client-claude-1", "reason": "usage_limit" })).len(),
        1
    );
}

/// A turn Claude ran on its own fails as a host turn does, with its reset,
/// cause and words, under the ID the driver named it by (#2790).
#[test]
fn a_turn_claude_ran_on_its_own_fails_under_the_id_it_was_named_by() {
    let session = AgentInteractionSessionIdV1::new("interaction-claude-1").unwrap();
    let mapped = |kind: &str, payload: Value| {
        map_event(
            &session,
            &identity(),
            &ClaudeDch1ProviderEvent {
                sequence: 7,
                kind: kind.into(),
                payload,
            },
            1_000,
        )
    };
    let failure = json!({
        "reason": "rate_limit",
        "resetsAtMs": 1_800_000_000_000_i64,
        "cause": { "error": "rate_limit", "status": 429, "message": "You've hit your weekly limit" },
    });
    let mut hosts = failure.clone();
    hosts["clientMessageId"] = json!("provider-turn-result-1");
    let mut own = failure;
    own["turnId"] = json!("provider-turn-result-1");
    assert_eq!(
        mapped("provider_turn_failed", own).unwrap().mutations,
        mapped("turn_failed", hosts).unwrap().mutations
    );
    assert_eq!(
        mapped("provider_turn_failed", json!({ "reason": "rate_limit" }))
            .unwrap_err()
            .reason(),
        "provider_turn_failed_invalid"
    );
}

#[test]
fn claudes_own_cause_stays_with_the_failed_turn_before_its_failure() {
    let session = AgentInteractionSessionIdV1::new("interaction-claude-1").unwrap();
    let failed = |cause: Value| {
        map_event(
            &session,
            &identity(),
            &ClaudeDch1ProviderEvent {
                sequence: 7,
                kind: "turn_failed".into(),
                payload: json!({
                    "clientMessageId": "client-claude-1",
                    "reason": "provider_error",
                    "cause": cause,
                }),
            },
            1_000,
        )
        .unwrap()
        .mutations
        .into_iter()
        .map(|mutation| match mutation {
            AgentTimelineMutationV1::Append { item } => item,
            other => panic!("expected appended rows: {other:?}"),
        })
        .collect::<Vec<_>>()
    };
    let words = "API Error: 400 Claude Code 2.1.234 does not support this model; \
                 version 2.1.290 or newer is required.";
    let rows = failed(json!({
        "error": "unknown",
        "status": 400,
        "message": words,
        "requiredRuntimeVersion": "2.1.290",
    }));
    let [evidence, error, terminal] = rows.as_slice() else {
        panic!("expected the cause, Claude's words, then the failure: {rows:?}");
    };
    assert_eq!(
        evidence.body,
        AgentTimelineItemBodyV1::ProviderEvidence {
            namespace: "provider.claude".into(),
            kind: dure_app::AGENT_TURN_FAILURE_CAUSE_EVIDENCE_KIND_V1.into(),
            value: json!({
                "error": "unknown",
                "status": 400,
                "requiredRuntimeVersion": "2.1.290",
            }),
        }
    );
    assert_eq!(
        error.body,
        AgentTimelineItemBodyV1::Error {
            code: dure_app::AGENT_PROVIDER_ERROR_CODE_V1.into(),
            message: words.into(),
        }
    );
    for row in [evidence, error] {
        assert_eq!(row.client_message_id, terminal.client_message_id);
    }
    assert_eq!(
        terminal.body,
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::TurnFailed,
            detail: Some("provider_error".into()),
        }
    );

    // A dropped connection has no status; without words the class stands in.
    // A required version that is no version is dropped.
    let rows = failed(json!({
        "error": "server_error",
        "status": null,
        "message": null,
        "requiredRuntimeVersion": "2.1",
    }));
    assert_eq!(
        rows.iter().map(|row| row.body.clone()).collect::<Vec<_>>()[..2],
        [
            AgentTimelineItemBodyV1::ProviderEvidence {
                namespace: "provider.claude".into(),
                kind: dure_app::AGENT_TURN_FAILURE_CAUSE_EVIDENCE_KIND_V1.into(),
                value: json!({ "error": "server_error", "status": null }),
            },
            AgentTimelineItemBodyV1::Error {
                code: dure_app::AGENT_PROVIDER_ERROR_CODE_V1.into(),
                message: "server_error".into(),
            },
        ]
    );
    // A malformed cause is dropped, never the failure it came with.
    for cause in [
        json!({ "error": "Server Error", "status": 99, "message": "" }),
        json!("unknown"),
    ] {
        let rows = failed(cause);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(matches!(
            rows[0].body,
            AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::TurnFailed,
                ..
            }
        ));
    }
}

#[test]
fn a_prompt_claude_holds_is_kept_on_that_prompts_client_message() {
    let session = AgentInteractionSessionIdV1::new("interaction-claude-1").unwrap();
    let held = |payload: Value| {
        map_event(
            &session,
            &identity(),
            &ClaudeDch1ProviderEvent {
                sequence: 9,
                kind: "provider_prompt_state".into(),
                payload,
            },
            1_000,
        )
        .map(|commit| commit.mutations)
    };
    for state in ["waiting", "started", "canceled"] {
        let mutations =
            held(json!({ "clientMessageId": "client-claude-1", "state": state })).unwrap();
        let [AgentTimelineMutationV1::Append { item }] = mutations.as_slice() else {
            panic!("expected one evidence row: {mutations:?}");
        };
        assert_eq!(
            item.body,
            AgentTimelineItemBodyV1::ProviderEvidence {
                namespace: "provider.claude".into(),
                kind: dure_app::AGENT_PROMPT_STATE_EVIDENCE_KIND_V1.into(),
                value: json!({ "state": state }),
            }
        );
        assert_eq!(
            item.client_message_id
                .as_ref()
                .map(AgentClientMessageIdV1::as_str),
            Some("client-claude-1")
        );
        // Provider history matches rows by provider message id; this one is
        // no message the provider recorded.
        assert_eq!(item.provider_message_id, None);
    }
    // A state outside the shared vocabulary, or a report that names no
    // prompt, is refused rather than kept as a fact readers would misread.
    for payload in [
        json!({ "clientMessageId": "client-claude-1", "state": "queued" }),
        json!({ "state": "waiting" }),
    ] {
        assert_eq!(
            held(payload).unwrap_err().reason(),
            "provider_prompt_state_invalid"
        );
    }
}

/// A Query that moves to this build's host ends without a word (#2553): its
/// exit is committed, so the replay goes on from after it, but no row says
/// the session ended, and the next launch's start adds none either. A Query
/// that is not moving ends as before, with a row.
#[tokio::test]
async fn a_moving_query_ends_without_a_row() {
    for moving in [true, false] {
        let temp_dir = TempDir::new().unwrap();
        let store = fixture(&temp_dir.path().join("domain.sqlite")).await;
        let exit = json!({
            "events": [{
                "sequence": 1,
                "kind": "query_exited",
                "payload": { "code": 0, "signal": null }
            }],
            "gap": null,
            "hasMore": false,
            "latestSequence": 1,
            "nextAfterSequence": 1
        });
        let snapshot = json!({ "observedThroughSequence": 1, "requests": [] });
        let transport = FakeTransport::new(Arc::clone(&store), [exit], [snapshot]);
        let moves = Arc::new(ClaudeQueryMoves::default());
        if moving {
            moves.begin(&identity().runtime_generation);
        }
        let bridge = ClaudeTimelineBridge::new(
            Arc::new(AgentConversationService::new(Arc::clone(&store))),
            transport,
            AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
            identity(),
        )
        .unwrap()
        .with_moves(moves);
        bridge
            .reconcile_retired_provider_projection()
            .await
            .unwrap();

        let exits = tail(&store)
            .await
            .rows
            .iter()
            .filter(|row| {
                matches!(
                    row.item.body,
                    AgentTimelineItemBodyV1::Lifecycle {
                        state: dure_app::AgentTimelineLifecycleStateV1::SessionExited,
                        ..
                    }
                )
            })
            .count();
        assert_eq!(exits, usize::from(!moving), "moving: {moving}");
        assert!(bridge.query_exited());
    }
}

/// When a backend handover drops streamed words past the Host's replay bound
/// (`provider_replay_gap`), finishing the turn backfills the assistant's
/// answer from Claude's own JSONL transcript so the finished message is whole
/// (#2565).
#[tokio::test]
async fn a_replay_gap_during_handover_is_backfilled_from_the_claude_transcript_on_turn_end() {
    let temp_dir = TempDir::new().unwrap();
    let store = fixture_with_provider_ref(&temp_dir.path().join("domain.sqlite"), None).await;
    let transcript_home = temp_dir.path().join("claude-home");
    let project_dir = transcript_home.join("projects/workspace-project");
    std::fs::create_dir_all(&project_dir).unwrap();
    let full_answer = "w1 w2 w3 w4 w5 w6 w7 w8 w9 w10";
    let transcript_path = project_dir.join("claude-session-gap.jsonl");
    let transcript_body = format!(
        "{}\n{}\n",
        json!({
            "type": "user",
            "uuid": "user-1",
            "message": { "role": "user", "content": "count to ten" },
        }),
        json!({
            "type": "assistant",
            "uuid": "asst-1",
            "message": {
                "id": "msg_gap_1",
                "role": "assistant",
                "content": [{ "type": "text", "text": full_answer }],
            },
        }),
    );
    std::fs::write(&transcript_path, transcript_body).unwrap();

    let service = Arc::new(AgentConversationService::new(Arc::clone(&store)));
    // First backend receives the session init, turn start, and the prefix
    // before handover (sequences 1..=3).
    let before_handover = FakeTransport::new(
        Arc::clone(&store),
        [json!({
            "events": [
                {
                    "sequence": 1,
                    "kind": "provider_session_initialized",
                    "payload": { "providerSessionId": "claude-session-gap" }
                },
                {
                    "sequence": 2,
                    "kind": "turn_started",
                    "payload": { "clientMessageId": "turn-gap-1" }
                },
                {
                    "sequence": 3,
                    "kind": "assistant_delta",
                    "payload": {
                        "providerMessageId": "msg_gap_1",
                        "blockIndex": 0,
                        "text": "w1 w2 "
                    }
                }
            ],
            "gap": null,
            "hasMore": false,
            "latestSequence": 3,
            "nextAfterSequence": 3
        })],
        [json!({ "observedThroughSequence": 3, "requests": [] })],
    );
    let first_bridge = ClaudeTimelineBridge::new(
        Arc::clone(&service),
        before_handover,
        AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
        identity(),
    )
    .unwrap()
    .with_transcript_home(Some(transcript_home.clone()));
    first_bridge.reconcile().await.unwrap();

    // New backend takes over after the Host dropped sequences 4..=9
    // ("w3 w4 w5 w6 w7 w8 "), receiving the tail, completion, and turn end.
    let after_handover = FakeTransport::new(
        Arc::clone(&store),
        [json!({
            "events": [
                {
                    "sequence": 10,
                    "kind": "assistant_delta",
                    "payload": {
                        "providerMessageId": "msg_gap_1",
                        "blockIndex": 0,
                        "text": "w9 w10"
                    }
                },
                {
                    "sequence": 11,
                    "kind": "assistant_message_completed",
                    "payload": {
                        "providerMessageId": "msg_gap_1",
                        "blockCount": 1,
                        "parentToolUseId": null,
                        "providerSessionId": "claude-session-gap"
                    }
                },
                {
                    "sequence": 12,
                    "kind": "turn_completed",
                    "payload": {
                        "clientMessageId": "turn-gap-1",
                        "result": null
                    }
                }
            ],
            "gap": {
                "requestedAfter": 3,
                "droppedThrough": 9
            },
            "hasMore": false,
            "latestSequence": 12,
            "nextAfterSequence": 12
        })],
        [json!({ "observedThroughSequence": 12, "requests": [] })],
    );
    let second_bridge = ClaudeTimelineBridge::new(
        Arc::clone(&service),
        after_handover,
        AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
        identity(),
    )
    .unwrap()
    .with_transcript_home(Some(transcript_home));
    second_bridge.reconcile().await.unwrap();

    let page = tail(&store).await;
    assert!(page.rows.iter().any(|row| matches!(
        &row.item.body,
        AgentTimelineItemBodyV1::HistoryBoundary { reason, .. } if reason == "provider_replay_gap"
    )));
    let assistant_messages: Vec<String> = page
        .rows
        .iter()
        .filter_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::Message {
                role: dure_app::AgentTimelineMessageRoleV1::Assistant,
                markdown,
            } => Some(markdown.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(assistant_messages, vec![full_answer.to_owned()]);
}

/// A Host may push again what it never heard acknowledged. An event that has
/// outlived its receipt is acknowledged without writing, and the next one
/// lands.
#[tokio::test]
async fn an_event_pushed_again_after_its_receipt_is_gone_is_acknowledged_and_the_stream_goes_on() {
    let temp_dir = TempDir::new().unwrap();
    let path = temp_dir.path().join("domain.sqlite");
    let store = fixture_with_provider_ref(&path, None).await;
    let transport = FakeTransport::new(Arc::clone(&store), [], []);
    let session = AgentInteractionSessionIdV1::new("interaction-claude").unwrap();
    let bridge = ClaudeTimelineBridge::new(
        Arc::new(AgentConversationService::new(Arc::clone(&store))),
        transport.clone(),
        session.clone(),
        identity(),
    )
    .unwrap();
    let last = dure_app_sqlite::KEPT_SOURCE_RECEIPTS + 1;
    for sequence in 1..=last {
        bridge
            .ingest_pushed(&claude_session_initialized(sequence))
            .await
            .unwrap();
    }
    crate::timeline_bridge_test_support::trim_receipts(&path).await;
    let binding = store.agent_interaction(&session).await.unwrap();

    bridge
        .ingest_pushed(&claude_session_initialized(1))
        .await
        .unwrap();
    assert_eq!(store.agent_interaction(&session).await.unwrap(), binding);
    let (action, payload) = transport.calls().pop().unwrap();
    assert_eq!(
        (action.as_str(), &payload["sequence"]),
        ("ack", &json!(last))
    );

    bridge
        .ingest_pushed(&claude_session_initialized(last + 1))
        .await
        .unwrap();
    let cursor = store
        .agent_provider_cursor(&session, &runtime())
        .await
        .unwrap();
    assert_eq!(cursor.committed_through_sequence, last + 1);
}

/// A steer the host read and never answered may have reached Claude, and
/// the bridge says so. One that never left is a refusal (#4301).
#[tokio::test]
async fn a_steer_the_host_never_answered_says_so() {
    use tokio::io::AsyncReadExt;

    let temp_dir = TempDir::new().unwrap();
    let store = fixture(&temp_dir.path().join("domain.sqlite")).await;
    let interaction = AgentInteractionSessionIdV1::new("interaction-claude").unwrap();
    let (near, mut far) = tokio::net::UnixStream::pair().unwrap();
    let (host, _events, _terminal) = ClaudeDch1Client::from_stream(near, "host-generation-1");
    let bridge = ClaudeTimelineBridge::new(
        Arc::new(AgentConversationService::new(Arc::clone(&store))),
        host,
        interaction.clone(),
        identity(),
    )
    .unwrap();
    let binding = AgentInteractionBindingV1 {
        runtime: runtime(),
        ..store
            .agent_interaction(&interaction)
            .await
            .unwrap()
            .unwrap()
    };
    let steer = AgentStartTurnIntentV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: interaction.clone(),
        runtime: runtime(),
        turn_id: dure_app::AgentTurnIdV1::new("turn-1").unwrap(),
        client_message_id: AgentClientMessageIdV1::new("follow-up-1").unwrap(),
        input: "and the summary".into(),
        requested_at_ms: 20,
    };
    // The host reads the request and ends without a response.
    let host_ends = tokio::spawn(async move {
        let mut request = vec![0_u8; 64 * 1024];
        assert!(far.read(&mut request).await.unwrap() > 0);
    });

    let unanswered = bridge.steer_turn(&binding, &steer).await.unwrap_err();
    host_ends.await.unwrap();
    assert_eq!(
        unanswered.code,
        crate::agent_conversation::STEER_UNANSWERED,
        "{unanswered:?}"
    );

    // The connection is gone: this one never left.
    let not_sent = bridge.steer_turn(&binding, &steer).await.unwrap_err();
    assert_eq!(not_sent.code, "claude_dch1", "{not_sent:?}");
}

/// When a local Claude steer got no answer (leaving an unconfirmed line for
/// someone's queued message, or a waiting copy for Dure's own input), the
/// host's own `user_message_accepted` event settles the effect as accepted,
/// takes back any waiting copy, and removes the unconfirmed line (#4301).
#[tokio::test]
async fn user_message_accepted_settles_unconfirmed_steer_and_waiting_copy() {
    use dure_app::AgentQueuedTurnStore as _;

    let temp_dir = TempDir::new().unwrap();
    let store = fixture(&temp_dir.path().join("domain.sqlite")).await;
    let interaction = AgentInteractionSessionIdV1::new("interaction-claude").unwrap();
    let service = Arc::new(AgentConversationService::new(Arc::clone(&store)));
    let binding = store
        .agent_interaction(&interaction)
        .await
        .unwrap()
        .unwrap();

    // Start an active turn on this runtime.
    let start = AgentStartTurnIntentV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: interaction.clone(),
        runtime: binding.runtime.clone(),
        turn_id: dure_app::AgentTurnIdV1::new("turn-1").unwrap(),
        client_message_id: AgentClientMessageIdV1::new("prompt-1").unwrap(),
        input: "start".into(),
        requested_at_ms: 10,
    };
    store.record_agent_turn_intent(&start, None).await.unwrap();
    store
        .complete_agent_turn_effect(&dure_app::AgentCompleteTurnEffectV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: interaction.clone(),
            runtime: binding.runtime.clone(),
            client_message_id: start.client_message_id.clone(),
            state: dure_app::AgentTurnEffectStateV1::Accepted,
            provider_receipt: Some(json!({ "acceptedEventSequence": 1 })),
            updated_at_ms: 11,
        })
        .await
        .unwrap();

    // 1. Person's queued steer gets no answer -> unconfirmed + error line.
    let person = AgentStartTurnIntentV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: interaction.clone(),
        runtime: binding.runtime.clone(),
        turn_id: dure_app::AgentTurnIdV1::new("turn-person").unwrap(),
        client_message_id: AgentClientMessageIdV1::new("person-steer-1").unwrap(),
        input: "check clippy too".into(),
        requested_at_ms: 12,
    };
    store
        .queue_agent_input(
            &person,
            Some(dure_app::AgentInputOriginV1::Person),
            dure_app::AgentQueuedInputRouteV1::Sent,
        )
        .await
        .unwrap();
    // 2. Dure's own queued input gets no answer -> fallback copy waits.
    let own = AgentStartTurnIntentV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: interaction.clone(),
        runtime: binding.runtime.clone(),
        turn_id: dure_app::AgentTurnIdV1::new("turn-own").unwrap(),
        client_message_id: AgentClientMessageIdV1::new("own-steer-1").unwrap(),
        input: "internal notice".into(),
        requested_at_ms: 13,
    };
    store
        .queue_agent_input(&own, None, dure_app::AgentQueuedInputRouteV1::Backend(None))
        .await
        .unwrap();

    // Drain person's message and record unanswered failure.
    let person_claim = store
        .claim_queued_agent_steer(&interaction, &binding.runtime, 14)
        .await
        .unwrap()
        .unwrap();
    assert!(person_claim.sent);
    store
        .complete_agent_turn_effect(&dure_app::AgentCompleteTurnEffectV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: interaction.clone(),
            runtime: binding.runtime.clone(),
            client_message_id: person.client_message_id.clone(),
            state: dure_app::AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(json!({
                "errorCode": dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE
            })),
            updated_at_ms: 15,
        })
        .await
        .unwrap();

    // Drain Dure's own input and record steer_unanswered failure -> fallback waits.
    let own_claim = store
        .claim_queued_agent_steer(&interaction, &binding.runtime, 16)
        .await
        .unwrap()
        .unwrap();
    assert!(!own_claim.sent);
    store
        .complete_agent_turn_effect(&dure_app::AgentCompleteTurnEffectV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: interaction.clone(),
            runtime: binding.runtime.clone(),
            client_message_id: own.client_message_id.clone(),
            state: dure_app::AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(json!({ "errorCode": "steer_unanswered" })),
            updated_at_ms: 17,
        })
        .await
        .unwrap();

    let read_tail = || async {
        let AgentTimelineReadV1::Page { page } = service
            .read(&AgentTimelineReadRequestV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: interaction.clone(),
                direction: AgentTimelineReadDirectionV1::Tail,
                cursor: None,
                limit: 50,
            })
            .await
            .unwrap()
        else {
            panic!("expected page");
        };
        page
    };

    let before = read_tail().await;
    assert!(before.rows.iter().any(|row| {
        row.item.client_message_id.as_ref() == Some(&person.client_message_id)
            && matches!(&row.item.body, AgentTimelineItemBodyV1::Error { code, .. }
                if code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
    }));
    assert_eq!(before.queued_inputs.inputs.len(), 1);

    // Reconcile the host's events carrying `user_message_accepted` for both.
    let transport = FakeTransport::new(
        Arc::clone(&store),
        [json!({
            "events": [
                {
                    "sequence": 1,
                    "kind": "user_message_accepted",
                    "payload": { "clientMessageId": "person-steer-1" }
                },
                {
                    "sequence": 2,
                    "kind": "user_message_accepted",
                    "payload": { "clientMessageId": "own-steer-1" }
                }
            ],
            "gap": null,
            "hasMore": false,
            "latestSequence": 2,
            "nextAfterSequence": 2
        })],
        [json!({ "observedThroughSequence": 2, "requests": [] })],
    );
    let mut notices = service.subscribe();
    let bridge = ClaudeTimelineBridge::new(
        Arc::clone(&service),
        transport,
        interaction.clone(),
        identity(),
    )
    .unwrap();
    bridge.reconcile().await.unwrap();

    // Both effects are now accepted, the waiting copy is taken back, the
    // unconfirmed line is gone, and a Timeline notification fired.
    for id in [&person.client_message_id, &own.client_message_id] {
        let effect = store
            .agent_input_effect(&interaction, id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            effect.state,
            dure_app::AgentTurnEffectStateV1::Accepted,
            "{id}"
        );
    }
    let after = read_tail().await;
    assert!(after.queued_inputs.inputs.is_empty());
    assert!(!after.rows.iter().any(|row| {
        matches!(&row.item.body, AgentTimelineItemBodyV1::Error { code, .. }
            if code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
    }));
    let notice = notices.try_recv().unwrap();
    assert!(
        notice
            .kinds
            .contains(&crate::agent_conversation::AgentConversationNotificationKindV1::Timeline)
    );
}

/// If the host's `user_message_accepted` event settles the effect before a
/// broken socket reports the steer unanswered, `steer_turn` succeeds as
/// accepted instead of failing with an unconfirmed or conflict error (#4301).
#[tokio::test]
async fn steer_turn_returns_accepted_when_event_settles_before_unanswered_reply() {
    struct EventBeatsUnansweredReply {
        service: Arc<AgentConversationService<SqliteDomainStore>>,
        interaction: AgentInteractionSessionIdV1,
    }

    impl crate::agent_conversation::AgentProviderCommands for EventBeatsUnansweredReply {
        fn start_turn<'a>(
            &'a self,
            _binding: &'a AgentInteractionBindingV1,
            _intent: &'a AgentStartTurnIntentV1,
        ) -> crate::agent_conversation::AgentProviderCommandFuture<'a> {
            Box::pin(async { Ok(json!({ "acceptedEventSequence": 1 })) })
        }

        fn steers(&self) -> bool {
            true
        }

        fn steer_turn<'a>(
            &'a self,
            binding: &'a AgentInteractionBindingV1,
            intent: &'a AgentStartTurnIntentV1,
        ) -> crate::agent_conversation::AgentProviderCommandFuture<'a> {
            let service = Arc::clone(&self.service);
            let interaction = self.interaction.clone();
            let runtime = binding.runtime.clone();
            let client_message_id = intent.client_message_id.clone();
            Box::pin(async move {
                service
                    .commit_provider_event(&dure_app::AgentProviderEventCommitV1 {
                        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                        interaction_session_id: interaction,
                        event: dure_app::AgentProviderEventIdentityV1 {
                            runtime,
                            sequence: 1,
                        },
                        source_fingerprint: "accept-race-1".into(),
                        mutations: vec![dure_app::AgentTimelineMutationV1::AcceptInput {
                            client_message_id,
                            accepted_at_ms: 30,
                        }],
                        recorded_at_ms: 30,
                    })
                    .await
                    .unwrap();
                Err(crate::agent_conversation::steer_unanswered("claude"))
            })
        }

        fn answer_pending<'a>(
            &'a self,
            _binding: &'a AgentInteractionBindingV1,
            _intent: &'a dure_app::AgentPendingAnswerIntentV1,
            _request: &'a dure_app::AgentPendingRequestV1,
        ) -> crate::agent_conversation::AgentProviderCommandFuture<'a> {
            Box::pin(async { Ok(json!({})) })
        }

        fn interrupt_turn<'a>(
            &'a self,
            _binding: &'a AgentInteractionBindingV1,
            _request: &'a dure_app::AgentInterruptTurnRequestV1,
        ) -> crate::agent_conversation::AgentProviderCommandFuture<'a> {
            Box::pin(async { Ok(json!({})) })
        }
    }

    let temp_dir = TempDir::new().unwrap();
    let store = fixture(&temp_dir.path().join("domain.sqlite")).await;
    let interaction = AgentInteractionSessionIdV1::new("interaction-claude").unwrap();
    let service = Arc::new(AgentConversationService::new(Arc::clone(&store)));
    let binding = store
        .agent_interaction(&interaction)
        .await
        .unwrap()
        .unwrap();
    let provider = EventBeatsUnansweredReply {
        service: Arc::clone(&service),
        interaction: interaction.clone(),
    };
    let start = AgentStartTurnIntentV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: interaction.clone(),
        runtime: binding.runtime.clone(),
        turn_id: dure_app::AgentTurnIdV1::new("turn-1").unwrap(),
        client_message_id: AgentClientMessageIdV1::new("prompt-1").unwrap(),
        input: "start".into(),
        requested_at_ms: 10,
    };
    service.start_turn(&provider, &start, None).await.unwrap();

    let steer = AgentStartTurnIntentV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: interaction.clone(),
        runtime: binding.runtime.clone(),
        turn_id: start.turn_id.clone(),
        client_message_id: AgentClientMessageIdV1::new("race-steer-1").unwrap(),
        input: "follow up".into(),
        requested_at_ms: 20,
    };
    let receipt = service
        .steer_turn(
            &provider,
            &steer,
            Some(dure_app::AgentInputOriginV1::Person),
        )
        .await
        .unwrap();
    assert_eq!(receipt.state, dure_app::AgentTurnEffectStateV1::Accepted);
}

/// How the host ends a `start_turn` it read.
#[derive(Clone, Copy)]
enum HostAnswer {
    /// Its connection breaks before any response.
    Lost,
    /// It answers that it did not take the turn.
    Refused,
}

/// Claude's bridge over a real host connection, for a new turn whose
/// command the host reads and then ends as `answer` says.
struct StartOverHost {
    _root: TempDir,
    store: Arc<SqliteDomainStore>,
    service: Arc<AgentConversationService<SqliteDomainStore>>,
    bridge: ClaudeTimelineBridge<SqliteDomainStore, ClaudeDch1Client>,
    host: Option<dure_backend_client::local_stream::LocalStream>,
    intent: AgentStartTurnIntentV1,
}

impl StartOverHost {
    async fn new() -> Self {
        let root = TempDir::new().unwrap();
        let store = fixture(&root.path().join("domain.sqlite")).await;
        let service = Arc::new(AgentConversationService::new(Arc::clone(&store)));
        let interaction = AgentInteractionSessionIdV1::new("interaction-claude").unwrap();
        let (near, host) = dure_backend_client::local_stream::LocalStream::pair().unwrap();
        let (client, _, _) = ClaudeDch1Client::from_stream(near, "host-generation-1");
        let bridge = ClaudeTimelineBridge::new(
            Arc::clone(&service),
            client,
            interaction.clone(),
            identity(),
        )
        .unwrap();
        Self {
            _root: root,
            store,
            service,
            bridge,
            host: Some(host),
            intent: AgentStartTurnIntentV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: interaction,
                runtime: runtime(),
                turn_id: dure_app::AgentTurnIdV1::new("turn-lost-1").unwrap(),
                client_message_id: AgentClientMessageIdV1::new("prompt-lost-1").unwrap(),
                input: "run the tests".into(),
                requested_at_ms: 10,
            },
        }
    }

    /// The host's own `user_message_accepted`, read as after a reattach: by
    /// a bridge over another connection to the same Query.
    async fn accepted_event(&self) {
        ClaudeTimelineBridge::new(
            Arc::clone(&self.service),
            FakeTransport::new(Arc::clone(&self.store), [], []),
            self.intent.interaction_session_id.clone(),
            identity(),
        )
        .unwrap()
        .ingest_pushed(&claude_event(
            1,
            "user_message_accepted",
            json!({ "clientMessageId": self.intent.client_message_id }),
        ))
        .await
        .unwrap();
    }

    /// Starts the turn. The host's event is stored before its answer when
    /// `event_first`.
    async fn start(
        &mut self,
        event_first: bool,
        answer: HostAnswer,
    ) -> Result<dure_app::AgentTurnEffectReceiptV1, AgentConversationErrorV1> {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let mut host = self.host.take().unwrap();
        let host_side = async {
            let mut request = vec![0_u8; 64 * 1024];
            assert!(host.read(&mut request).await.unwrap() > 0);
            if event_first {
                self.accepted_event().await;
            }
            if matches!(answer, HostAnswer::Refused) {
                let refusal = crate::claude_sdk_host_client::encode_frame(json!({
                    "error": { "reason": "query_busy" },
                    "hostGeneration": "host-generation-1",
                    "kind": "response",
                    "ok": false,
                    "requestSequence": 1,
                    "serverSequence": 1
                }))
                .unwrap();
                host.write_all(&refusal).await.unwrap();
            }
            drop(host);
        };
        let (started, ()) = tokio::join!(
            self.service.start_turn(&self.bridge, &self.intent, None),
            host_side
        );
        started
    }

    async fn effect(&self) -> dure_app::AgentTurnEffectReceiptV1 {
        self.store
            .agent_input_effect(
                &self.intent.interaction_session_id,
                &self.intent.client_message_id,
            )
            .await
            .unwrap()
            .unwrap()
    }

    fn accepted_receipt(&self) -> Option<Value> {
        Some(json!({
            "acceptedEventSequence": 1,
            "clientMessageId": self.intent.client_message_id
        }))
    }
}

/// The host's `user_message_accepted` is stored, and then the reply to
/// `start_turn` is lost: the caller gets the accepted turn, which stays as
/// the event left it (#4797).
#[tokio::test]
async fn a_start_whose_reply_is_lost_after_its_acceptance_is_accepted() {
    let mut start = StartOverHost::new().await;

    let receipt = start.start(true, HostAnswer::Lost).await.unwrap();

    assert_eq!(receipt.state, dure_app::AgentTurnEffectStateV1::Accepted);
    assert_eq!(receipt.intent, start.intent);
    assert_eq!(receipt.provider_receipt, start.accepted_receipt());
    assert_eq!(start.effect().await, receipt);
    let page = tail(&start.store).await;
    assert_eq!(
        page.active_turn.map(|turn| turn.client_message_id),
        Some(start.intent.client_message_id.clone())
    );
    assert!(!page.rows.iter().any(|row| matches!(
        &row.item.body,
        AgentTimelineItemBodyV1::Error { .. }
            | AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::TurnFailed,
                ..
            }
    )));
}

/// The reply is lost before the host's event is read: until then nobody
/// knows whether Claude has the message, so it is unconfirmed and not
/// refused. The event then settles it for a sender that asks again and for
/// a completion that comes again (#4797).
#[tokio::test]
async fn a_start_whose_reply_is_lost_before_its_acceptance_is_unconfirmed_until_the_event() {
    let mut start = StartOverHost::new().await;

    let lost = start.start(false, HostAnswer::Lost).await.unwrap_err();
    assert!(
        matches!(&lost, AgentConversationErrorV1::Provider(error)
            if error.code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE),
        "{lost:?}"
    );
    let unanswered = start.effect().await;
    assert_eq!(unanswered.state, dure_app::AgentTurnEffectStateV1::Failed);
    // The conversation says so too, before it closes the turn (#4817).
    let page = tail(&start.store).await;
    assert!(page.active_turn.is_none());
    let [.., said, closed] = page.rows.as_slice() else {
        panic!("{:?}", page.rows);
    };
    assert!(
        matches!(&said.item.body, AgentTimelineItemBodyV1::Error { code, .. }
            if code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
            && matches!(
                &closed.item.body,
                AgentTimelineItemBodyV1::Lifecycle {
                    state: AgentTimelineLifecycleStateV1::TurnFailed,
                    ..
                }
            ),
        "{:?}",
        page.rows
    );

    start.accepted_event().await;
    let page = tail(&start.store).await;
    assert_eq!(
        page.active_turn.map(|turn| turn.client_message_id),
        Some(start.intent.client_message_id.clone())
    );
    assert!(page.latest_failure.is_none());
    assert!(!page.rows.iter().any(|row| matches!(
        &row.item.body,
        AgentTimelineItemBodyV1::Error { .. }
            | AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::TurnFailed,
                ..
            }
    )));
    let accepted = start.effect().await;
    assert_eq!(accepted.state, dure_app::AgentTurnEffectStateV1::Accepted);
    assert_eq!(accepted.provider_receipt, start.accepted_receipt());

    // The host's connection is gone, so a second command would fail.
    let again = start
        .service
        .start_turn(&start.bridge, &start.intent, None)
        .await
        .unwrap();
    assert_eq!(again, accepted);
    let completed = start
        .store
        .complete_agent_turn_effect(&dure_app::AgentCompleteTurnEffectV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: start.intent.interaction_session_id.clone(),
            runtime: start.intent.runtime.clone(),
            client_message_id: start.intent.client_message_id.clone(),
            state: dure_app::AgentTurnEffectStateV1::Failed,
            provider_receipt: unanswered.provider_receipt,
            updated_at_ms: accepted.updated_at_ms + 1,
        })
        .await
        .unwrap();
    assert_eq!(completed, accepted);
    assert_eq!(start.effect().await, accepted);
}

/// The host answered that it did not take the turn. That is no lost reply:
/// it is stored as the refusal it is, and it conflicts with an acceptance
/// the host's event stored before it (#4797).
#[tokio::test]
async fn a_start_the_host_refuses_is_never_a_lost_reply() {
    let mut refused = StartOverHost::new().await;
    let error = refused.start(false, HostAnswer::Refused).await.unwrap_err();
    assert!(
        matches!(&error, AgentConversationErrorV1::Provider(error)
            if error.code == "claude_dch1"
                && error.detail == "dure_claude_timeline_bridge_remote_query_busy"),
        "{error:?}"
    );
    let effect = refused.effect().await;
    assert_eq!(effect.state, dure_app::AgentTurnEffectStateV1::Failed);
    assert_eq!(effect.provider_receipt.unwrap()["errorCode"], "claude_dch1");

    let mut accepted = StartOverHost::new().await;
    let error = accepted.start(true, HostAnswer::Refused).await.unwrap_err();
    assert!(
        matches!(
            &error,
            AgentConversationErrorV1::Store(
                dure_app::DomainStoreErrorV1::IdempotencyConflict { .. }
            )
        ),
        "{error:?}"
    );
    let effect = accepted.effect().await;
    assert_eq!(effect.state, dure_app::AgentTurnEffectStateV1::Accepted);
    assert_eq!(effect.provider_receipt, accepted.accepted_receipt());
}

/// A Claude Query whose SDK host takes model and effort picks in place records
/// `session_turn_settings` evidence on `initialized`, on a picked turn start,
/// and from Claude's JSONL transcript when a turn completes (#2718). Covers
/// message-id-scoped transcript reads (preventing synthetic/unflushed turns
/// from reading stale prior-turn settings), mid-turn and between-turn adoption
/// hydration, duplicate replay idempotence, and older SDK hosts.
#[tokio::test]
async fn claude_turn_settings_evidence_confirms_picks_from_transcript_and_skips_older_hosts() {
    let temp_dir = TempDir::new().unwrap();
    let transcript_home = temp_dir.path().join("claude-home");
    let project_dir = transcript_home.join("projects").join("demo");
    std::fs::create_dir_all(&project_dir).unwrap();
    let session_id = "claude-session-turn-settings-1";
    let transcript = project_dir.join(format!("{session_id}.jsonl"));
    let write_record = |record: Value| {
        let mut line = serde_json::to_string(&record).unwrap();
        line.push('\n');
        use std::io::Write as _;
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&transcript)
            .unwrap()
            .write_all(line.as_bytes())
            .unwrap();
    };
    let write_assistant = |message_id: &str, requested_model: &str, effort: &str| {
        write_record(json!({
            "type": "assistant",
            "isSidechain": false,
            "requestedModel": requested_model,
            "effort": effort,
            "message": { "id": message_id, "model": requested_model },
        }));
    };

    let store = fixture_with_provider_ref(&temp_dir.path().join("domain.sqlite"), None).await;
    let service = Arc::new(AgentConversationService::new(Arc::clone(&store)));
    let bridge = ClaudeTimelineBridge::new(
        Arc::clone(&service),
        FakeTransport::new(Arc::clone(&store), [], []),
        AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
        identity(),
    )
    .unwrap()
    .with_transcript_home(Some(transcript_home.clone()));

    let turn_settings_rows = || async {
        tail(&store)
            .await
            .rows
            .into_iter()
            .filter_map(|row| match row.item.body {
                AgentTimelineItemBodyV1::ProviderEvidence { kind, value, .. }
                    if kind == "session_turn_settings" =>
                {
                    Some(value)
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    // 1. Bind on a host that takes turn settings: emits initial `ran` row.
    bridge
        .ingest_pushed(&claude_event(
            1,
            "initialized",
            json!({
                "providerSessionId": session_id,
                "takesTurnSettings": true,
                "model": "opus",
                "effort": "low",
            }),
        ))
        .await
        .unwrap();
    // Duplicate replay of seq 1 must be a no-op.
    bridge
        .ingest_pushed(&claude_event(
            1,
            "initialized",
            json!({
                "providerSessionId": session_id,
                "takesTurnSettings": true,
                "model": "opus",
                "effort": "low",
            }),
        ))
        .await
        .unwrap();
    assert_eq!(
        turn_settings_rows().await,
        vec![json!({
            "phase": "ran",
            "model": "opus",
            "effort": "low",
        })]
    );

    // 2. Picked turn start emits `started`; main-thread assistant reply +
    // turn completion reads the exact message id from the transcript.
    bridge
        .ingest_pushed(&claude_event(
            2,
            "user_message_accepted",
            json!({
                "clientMessageId": "msg-1",
                "turnSettings": { "model": "sonnet", "effort": "ultracode" },
            }),
        ))
        .await
        .unwrap();
    write_assistant("pm-1", "claude-sonnet-5-6", "xhigh");
    bridge
        .ingest_pushed(&claude_event(
            3,
            "assistant_message_completed",
            json!({
                "blockCount": 1,
                "parentToolUseId": null,
                "providerMessageId": "pm-1",
                "providerSessionId": session_id,
            }),
        ))
        .await
        .unwrap();
    bridge
        .ingest_pushed(&claude_event(
            4,
            "turn_completed",
            json!({ "clientMessageId": "msg-1", "result": null }),
        ))
        .await
        .unwrap();
    assert_eq!(
        turn_settings_rows().await,
        vec![
            json!({ "phase": "ran", "model": "opus", "effort": "low" }),
            json!({ "phase": "started", "model": "sonnet", "effort": "ultracode" }),
            json!({ "phase": "ran", "model": "claude-sonnet-5-6", "effort": "xhigh" }),
        ]
    );

    // 3. Synthetic assistant message during an unconfirmed pick must NOT read
    // the previous turn's (`pm-1`) settings or emit stale `ran`.
    bridge
        .ingest_pushed(&claude_event(
            5,
            "user_message_accepted",
            json!({
                "clientMessageId": "msg-synth",
                "turnSettings": { "model": "fable", "effort": "high" },
            }),
        ))
        .await
        .unwrap();
    write_record(json!({
        "type": "assistant",
        "isSidechain": false,
        "message": { "id": "pm-synth", "model": "<synthetic>" },
    }));
    bridge
        .ingest_pushed(&claude_event(
            6,
            "assistant_message_completed",
            json!({
                "blockCount": 1,
                "parentToolUseId": null,
                "providerMessageId": "pm-synth",
                "providerSessionId": session_id,
            }),
        ))
        .await
        .unwrap();
    bridge
        .ingest_pushed(&claude_event(
            7,
            "turn_completed",
            json!({ "clientMessageId": "msg-synth", "result": null }),
        ))
        .await
        .unwrap();
    assert_eq!(
        turn_settings_rows().await.len(),
        4,
        "only `started` was added; no stale `ran` refuting fable/high"
    );

    // 4. Mid-turn adoption AFTER `assistant_message_completed` (and tool_started)
    // was already committed by the previous backend: hydrating from the durable
    // timeline recovers `pm-mid` so `turn_completed` still reads the transcript.
    bridge
        .ingest_pushed(&claude_event(
            8,
            "user_message_accepted",
            json!({
                "clientMessageId": "msg-mid",
                "turnSettings": { "model": "fable", "effort": "high" },
            }),
        ))
        .await
        .unwrap();
    write_assistant("pm-mid", "claude-fable-5-2[1m]", "high");
    bridge
        .ingest_pushed(&claude_event(
            9,
            "tool_started",
            json!({
                "input": { "command": "pwd" },
                "name": "Bash",
                "parentToolUseId": null,
                "providerMessageId": "pm-mid",
                "toolCallId": "tool-mid-1",
            }),
        ))
        .await
        .unwrap();
    bridge
        .ingest_pushed(&claude_event(
            10,
            "assistant_message_completed",
            json!({
                "blockCount": 1,
                "parentToolUseId": null,
                "providerMessageId": "pm-mid",
                "providerSessionId": session_id,
            }),
        ))
        .await
        .unwrap();

    let adopted = ClaudeTimelineBridge::new(
        Arc::clone(&service),
        FakeTransport::new(Arc::clone(&store), [], []),
        AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
        identity(),
    )
    .unwrap()
    .with_transcript_home(Some(transcript_home.clone()));
    adopted
        .validate_attached_snapshot(&json!({
            "queries": [{
                "identity": identity(),
                "providerSessionId": session_id,
                "takesTurnSettings": true,
            }]
        }))
        .unwrap();
    adopted
        .ingest_pushed(&claude_event(
            11,
            "turn_completed",
            json!({ "clientMessageId": "msg-mid", "result": null }),
        ))
        .await
        .unwrap();
    assert_eq!(
        turn_settings_rows().await.last(),
        Some(&json!({
            "phase": "ran",
            "model": "claude-fable-5-2[1m]",
            "effort": "high",
        }))
    );

    // 5. Between-turns adoption followed by an unchanged turn hydrates
    // `last_ran` (`claude-fable-5-2[1m]` / `high`) and emits no spurious `started`.
    let adopted_idle = ClaudeTimelineBridge::new(
        Arc::clone(&service),
        FakeTransport::new(Arc::clone(&store), [], []),
        AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
        identity(),
    )
    .unwrap()
    .with_transcript_home(Some(transcript_home.clone()));
    adopted_idle
        .validate_attached_snapshot(&json!({
            "queries": [{
                "identity": identity(),
                "providerSessionId": session_id,
                "takesTurnSettings": true,
            }]
        }))
        .unwrap();
    let count_before_unchanged = turn_settings_rows().await.len();
    adopted_idle
        .ingest_pushed(&claude_event(
            12,
            "user_message_accepted",
            json!({
                "clientMessageId": "msg-unchanged",
                "turnSettings": { "model": "fable", "effort": "high" },
            }),
        ))
        .await
        .unwrap();
    assert_eq!(
        turn_settings_rows().await.len(),
        count_before_unchanged,
        "unchanged turn after between-turns adoption must not emit spurious `started`"
    );

    // 6. A replay gap that drops `assistant_message_completed` while only the
    // previous turn's reply (`pm-mid`) is on disk must leave the pick
    // unconfirmed instead of reading the previous turn's settings.
    adopted_idle
        .ingest_pushed(&claude_event(
            13,
            "user_message_accepted",
            json!({
                "clientMessageId": "msg-gap-pick",
                "turnSettings": { "model": "opus", "effort": "low" },
            }),
        ))
        .await
        .unwrap();
    let gap_transport = FakeTransport::new(
        Arc::clone(&store),
        [json!({
            "events": [{
                "sequence": 16,
                "kind": "turn_completed",
                "payload": { "clientMessageId": "msg-gap-pick", "result": null },
            }],
            "gap": { "requestedAfter": 13, "droppedThrough": 15 },
            "hasMore": false,
            "latestSequence": 16,
            "nextAfterSequence": 16,
        })],
        [json!({ "observedThroughSequence": 16, "requests": [] })],
    );
    let gap_bridge = ClaudeTimelineBridge::new(
        Arc::clone(&service),
        gap_transport,
        AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
        identity(),
    )
    .unwrap()
    .with_transcript_home(Some(transcript_home));
    gap_bridge
        .validate_attached_snapshot(&json!({
            "queries": [{
                "identity": identity(),
                "providerSessionId": session_id,
                "takesTurnSettings": true,
            }]
        }))
        .unwrap();
    let count_before_gap = turn_settings_rows().await.len();
    gap_bridge.reconcile().await.unwrap();
    assert_eq!(
        turn_settings_rows().await.len(),
        count_before_gap,
        "replay gap without this turn's assistant id must not record prior turn's settings"
    );

    // 7. An older host that omits `takesTurnSettings` writes no evidence.
    let older_store = fixture_with_provider_ref(&temp_dir.path().join("older.sqlite"), None).await;
    let older_bridge = bridge_over(&older_store);
    older_bridge
        .ingest_pushed(&claude_event(
            1,
            "initialized",
            json!({ "providerSessionId": null }),
        ))
        .await
        .unwrap();
    older_bridge
        .ingest_pushed(&claude_event(
            2,
            "turn_completed",
            json!({ "clientMessageId": "msg-old", "result": null }),
        ))
        .await
        .unwrap();
    assert!(!tail(&older_store).await.rows.iter().any(|row| matches!(
        &row.item.body,
        AgentTimelineItemBodyV1::ProviderEvidence { kind, .. }
            if kind == "session_turn_settings" || kind == "turn_settings"
    )));
}
