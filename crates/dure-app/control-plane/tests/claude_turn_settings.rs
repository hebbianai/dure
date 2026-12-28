use std::collections::VecDeque;
use std::io::Write as _;
use std::sync::{Arc, Mutex};

use dure_app::{
    AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentExecutionProfileV1, AgentIdV1,
    AgentInteractionBindingV1, AgentInteractionSessionIdV1, AgentProviderRuntimeFenceV1,
    AgentRecordV1, AgentTimelineEpochV1, AgentTimelineItemBodyV1, AgentTimelineReadDirectionV1,
    AgentTimelineReadRequestV1, AgentTimelineReadV1, AgentTimelineStore, DomainStore, ProjectIdV1,
    ProjectRecordV1, ProviderIdV1, WorkspaceIdV1, WorkspaceRecordV1,
};
use dure_app_sqlite::SqliteDomainStore;
use dure_control_plane::agent_conversation::AgentConversationService;
use dure_control_plane::claude_sdk_host_client::{
    ClaudeDch1EventFrame, ClaudeDch1ProviderEvent, ClaudeDch1QueryIdentity,
};
use dure_control_plane::claude_timeline_bridge::{
    ClaudeDch1Transport, ClaudeDch1TransportFuture, ClaudeTimelineBridge,
};
use serde_json::{Value, json};
use tempfile::TempDir;

#[derive(Clone)]
struct FakeTransport {
    state: Arc<Mutex<FakeState>>,
}

struct FakeState {
    replay: VecDeque<Value>,
    pending: VecDeque<Value>,
}

impl FakeTransport {
    fn new(
        replay: impl IntoIterator<Item = Value>,
        pending: impl IntoIterator<Item = Value>,
    ) -> Self {
        Self {
            state: Arc::new(Mutex::new(FakeState {
                replay: replay.into_iter().collect(),
                pending: pending.into_iter().collect(),
            })),
        }
    }
}

impl ClaudeDch1Transport for FakeTransport {
    fn call<'a>(&'a self, action: &'a str, _payload: Value) -> ClaudeDch1TransportFuture<'a> {
        let mut state = self.state.lock().unwrap();
        let value = match action {
            "replay" => state.replay.pop_front().expect("replay page"),
            "pending_snapshot" => state.pending.pop_front().expect("pending snapshot"),
            "history_page" => json!({
                "status": "complete",
                "offset": 0,
                "nextOffset": 0,
                "hasMore": false,
                "items": [],
            }),
            _ => Value::Null,
        };
        Box::pin(async move { Ok(value) })
    }
}

fn identity() -> ClaudeDch1QueryIdentity {
    ClaudeDch1QueryIdentity {
        runtime_generation: "runtime-claude-1".into(),
        query_epoch: "query-claude-1".into(),
        relay_id: "relay-claude-1".into(),
    }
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

async fn seed_store(db_path: &std::path::Path) -> Arc<SqliteDomainStore> {
    let store = Arc::new(SqliteDomainStore::open(db_path).await.unwrap());
    store
        .upsert_project(&ProjectRecordV1 {
            project_id: ProjectIdV1::new("project-1").unwrap(),
            display_name: "Project".into(),
            root_path: "/repo".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    store
        .upsert_workspace(&WorkspaceRecordV1 {
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            project_id: ProjectIdV1::new("project-1").unwrap(),
            root_path: "/repo".into(),
            base_commit_sha: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    store
        .upsert_agent(&AgentRecordV1 {
            agent_id: AgentIdV1::new("agent-claude").unwrap(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: ProviderIdV1::new("claude").unwrap(),
            display_name: "Claude".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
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
            provider_conversation_ref: None,
            runtime: AgentProviderRuntimeFenceV1 {
                runtime_generation: "runtime-claude-1".into(),
                provider_epoch: "query-claude-1".into(),
            },
            timeline_epoch: AgentTimelineEpochV1::new("timeline-1").unwrap(),
            binding_revision: 1,
            history_complete: true,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    store
}

async fn turn_settings_rows(store: &SqliteDomainStore) -> Vec<Value> {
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
        panic!("expected timeline page");
    };
    page.rows
        .into_iter()
        .filter_map(|row| match row.item.body {
            AgentTimelineItemBodyV1::ProviderEvidence { kind, value, .. }
                if kind == "session_turn_settings" =>
            {
                Some(value)
            }
            _ => None,
        })
        .collect()
}

/// End-to-end `session_turn_settings` evidence on `initialized`, picked turn
/// starts, message-id-scoped transcript confirmation, synthetic turns, mid-turn
/// and between-turn adoption hydration, replay gaps with only prior replies on
/// disk, duplicate replay, and older SDK hosts (#2718).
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

    let store = seed_store(&temp_dir.path().join("domain.sqlite")).await;
    let service = Arc::new(AgentConversationService::new(Arc::clone(&store)));
    let make_bridge = |transport: FakeTransport| {
        ClaudeTimelineBridge::new(
            Arc::clone(&service),
            transport,
            AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
            identity(),
        )
        .unwrap()
        .with_transcript_home(Some(transcript_home.clone()))
    };
    let bridge = make_bridge(FakeTransport::new([], []));

    // 1. Bind on a host that takes turn settings + duplicate replay idempotence.
    for _ in 0..2 {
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
    }
    assert_eq!(
        turn_settings_rows(&store).await,
        vec![json!({ "phase": "ran", "model": "opus", "effort": "low" })]
    );

    // 2. Picked turn start emits `started`; main-thread reply confirms from transcript.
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
        turn_settings_rows(&store).await,
        vec![
            json!({ "phase": "ran", "model": "opus", "effort": "low" }),
            json!({ "phase": "started", "model": "sonnet", "effort": "ultracode" }),
            json!({ "phase": "ran", "model": "claude-sonnet-5-6", "effort": "xhigh" }),
        ]
    );

    // 3. Synthetic assistant message during an unconfirmed pick never reads pm-1.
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
    assert_eq!(turn_settings_rows(&store).await.len(), 4);

    // 4. Mid-turn adoption after tool_started + assistant_message_completed.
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

    let snapshot = json!({
        "queries": [{
            "identity": identity(),
            "providerSessionId": session_id,
            "takesTurnSettings": true,
        }]
    });
    let adopted = make_bridge(FakeTransport::new([], []));
    adopted.validate_attached_snapshot(&snapshot).unwrap();
    adopted
        .ingest_pushed(&claude_event(
            11,
            "turn_completed",
            json!({ "clientMessageId": "msg-mid", "result": null }),
        ))
        .await
        .unwrap();
    assert_eq!(
        turn_settings_rows(&store).await.last(),
        Some(&json!({
            "phase": "ran",
            "model": "claude-fable-5-2[1m]",
            "effort": "high",
        }))
    );

    // 5. Between-turns adoption (including after `provider_session_initialized`)
    // followed by an unchanged turn emits no spurious `started`.
    bridge
        .ingest_pushed(&claude_event(
            12,
            "provider_session_initialized",
            json!({ "providerSessionId": session_id }),
        ))
        .await
        .unwrap();
    let adopted_idle = make_bridge(FakeTransport::new([], []));
    adopted_idle.validate_attached_snapshot(&snapshot).unwrap();
    let before_unchanged = turn_settings_rows(&store).await.len();
    adopted_idle
        .ingest_pushed(&claude_event(
            13,
            "user_message_accepted",
            json!({
                "clientMessageId": "msg-unchanged",
                "turnSettings": { "model": "fable", "effort": "high" },
            }),
        ))
        .await
        .unwrap();
    assert_eq!(turn_settings_rows(&store).await.len(), before_unchanged);

    // 6. Replay gap dropping `assistant_message_completed` while only the
    // previous reply (`pm-mid`) is on disk leaves the pick unconfirmed.
    adopted_idle
        .ingest_pushed(&claude_event(
            14,
            "user_message_accepted",
            json!({
                "clientMessageId": "msg-gap-pick",
                "turnSettings": { "model": "opus", "effort": "low" },
            }),
        ))
        .await
        .unwrap();
    let gap_bridge = make_bridge(FakeTransport::new(
        [json!({
            "events": [{
                "sequence": 17,
                "kind": "turn_completed",
                "payload": { "clientMessageId": "msg-gap-pick", "result": null },
            }],
            "gap": { "requestedAfter": 14, "droppedThrough": 16 },
            "hasMore": false,
            "latestSequence": 17,
            "nextAfterSequence": 17,
        })],
        [json!({ "observedThroughSequence": 17, "requests": [] })],
    ));
    gap_bridge.validate_attached_snapshot(&snapshot).unwrap();
    let before_gap = turn_settings_rows(&store).await.len();
    gap_bridge.reconcile().await.unwrap();
    assert_eq!(
        turn_settings_rows(&store).await.len(),
        before_gap,
        "replay gap without this turn's assistant id must not record prior turn's settings"
    );

    // 7. An older host that omits `takesTurnSettings` writes no evidence.
    let older_store = seed_store(&temp_dir.path().join("older.sqlite")).await;
    let older_service = Arc::new(AgentConversationService::new(Arc::clone(&older_store)));
    let older_bridge = ClaudeTimelineBridge::new(
        older_service,
        FakeTransport::new([], []),
        AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
        identity(),
    )
    .unwrap();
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
    assert!(turn_settings_rows(&older_store).await.is_empty());
}

/// Verifies Claude alias, `[1m]`, dated-release, 200k↔1M, catalog `default`,
/// `ultracode`↔`xhigh`, and synthetic `result-*` handling end-to-end (#2718).
#[tokio::test]
async fn claude_turn_settings_matching_handles_aliases_1m_catalog_and_ultracode() {
    let temp_dir = TempDir::new().unwrap();
    let store = seed_store(&temp_dir.path().join("match.sqlite")).await;
    let service = Arc::new(AgentConversationService::new(Arc::clone(&store)));
    let bridge = ClaudeTimelineBridge::new(
        service,
        FakeTransport::new([], []),
        AgentInteractionSessionIdV1::new("interaction-claude").unwrap(),
        identity(),
    )
    .unwrap();

    let mut seq = 0;
    let mut push = |kind: &str, payload: Value| {
        seq += 1;
        claude_event(seq, kind, payload)
    };

    // Start on a 1M canonical model at xhigh and publish a catalog mapping
    // `default` and `opus` to `claude-opus-5-5[1m]`.
    bridge
        .ingest_pushed(&push(
            "initialized",
            json!({
                "providerSessionId": "s-match",
                "takesTurnSettings": true,
                "model": "claude-opus-5-5[1m]",
                "effort": "xhigh",
            }),
        ))
        .await
        .unwrap();
    bridge
        .ingest_pushed(&push(
            "provider_catalog",
            json!({
                "models": [
                    { "value": "default", "resolvedModel": "claude-opus-5-5[1m]" },
                    { "value": "opus", "resolvedModel": "claude-opus-5-5[1m]" },
                    { "value": "sonnet", "resolvedModel": "claude-sonnet-5-6" },
                ]
            }),
        ))
        .await
        .unwrap();

    // Matching selections (aliases, dated [1m], ultracode) must emit NO `started`.
    for (idx, (model, effort)) in [
        ("default", "xhigh"),
        ("opus", "ultracode"),
        ("opus[1m]", "ultracode"),
        ("claude-opus-5-5-20260501[1m]", "xhigh"),
    ]
    .into_iter()
    .enumerate()
    {
        let before = turn_settings_rows(&store).await.len();
        bridge
            .ingest_pushed(&push(
                "user_message_accepted",
                json!({
                    "clientMessageId": format!("match-{idx}"),
                    "turnSettings": { "model": model, "effort": effort },
                }),
            ))
            .await
            .unwrap();
        assert_eq!(
            turn_settings_rows(&store).await.len(),
            before,
            "expected ({model}, {effort}) to match claude-opus-5-5[1m]/xhigh"
        );
    }

    // Differing selections (1M->200k switch, model change, effort change) MUST emit `started`.
    for (idx, (model, effort)) in [
        ("claude-opus-5-5", "xhigh"),
        ("sonnet", "xhigh"),
        ("opus", "high"),
        ("opus", "max"),
    ]
    .into_iter()
    .enumerate()
    {
        let before = turn_settings_rows(&store).await.len();
        bridge
            .ingest_pushed(&push(
                "user_message_accepted",
                json!({
                    "clientMessageId": format!("diff-{idx}"),
                    "turnSettings": { "model": model, "effort": effort },
                }),
            ))
            .await
            .unwrap();
        assert_eq!(
            turn_settings_rows(&store).await.len(),
            before + 1,
            "expected ({model}, {effort}) to differ from claude-opus-5-5[1m]/xhigh"
        );
        // Synthetic result-* fallback id must not cause stale `last_ran` emission.
        bridge
            .ingest_pushed(&push(
                "assistant_message_completed",
                json!({
                    "blockCount": 1,
                    "parentToolUseId": null,
                    "providerMessageId": format!("result-diff-{idx}"),
                    "providerSessionId": "s-match",
                }),
            ))
            .await
            .unwrap();
        bridge
            .ingest_pushed(&push(
                "turn_completed",
                json!({ "clientMessageId": format!("diff-{idx}"), "result": null }),
            ))
            .await
            .unwrap();
        assert_eq!(
            turn_settings_rows(&store).await.len(),
            before + 1,
            "synthetic result-* turn must not emit stale ran"
        );
    }
}
