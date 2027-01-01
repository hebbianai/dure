// End-to-end tests of `agent_unfinished.v1` Chat evaluation, dismissal,
// request validation, and persistent subscription over a real control-plane
// transport socket (#4859, #3323).
#[allow(dead_code)]
#[path = "../src/fixture_executable.rs"]
mod fixture_executable;
#[path = "../../provider-runtime/src/fixture_files.rs"]
pub mod fixture_files;

use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dure_app::{
    AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1, AGENT_SPAWN_SCHEMA_VERSION_V1,
    AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentClientMessageIdV1, AgentExecutionProfileV1,
    AgentGoalPutRequestV1, AgentGoalStatusV1, AgentGoalStore as _, AgentGoalWriter, AgentIdV1,
    AgentInteractionBindingV1, AgentInteractionProfileV1, AgentInteractionRequestIdV1,
    AgentInteractionSessionIdV1, AgentPendingRequestDraftV1, AgentPendingRequestKindV1,
    AgentProviderConversationPlanV1, AgentProviderEventCommitV1, AgentProviderEventIdentityV1,
    AgentProviderRuntimeFenceV1, AgentRecordV1, AgentRuntimeBindingAuthorityV1,
    AgentRuntimeCloseAdvanceRequestV1, AgentRuntimeCloseAdvanceV1, AgentRuntimeCloseIntentV1,
    AgentRuntimeCloseStore as _, AgentRuntimeReplacementV1, AgentRuntimeSelectionV1,
    AgentRuntimeSourceStopPolicyV1, AgentRuntimeTransitionAdvanceRequestV1,
    AgentRuntimeTransitionAdvanceV1, AgentRuntimeTransitionIntentV1,
    AgentRuntimeTransitionStore as _, AgentSpawnAuthorityV1, AgentSpawnJournalEventBodyV1,
    AgentSpawnJournalEventV1, AgentSpawnJournalStore as _, AgentSpawnLaunchPlanV1,
    AgentSpawnPermissionModeV1, AgentSpawnPlanDraftV1, AgentSpawnPreviewRequestV1,
    AgentSpawnRuntimePlanV1, AgentSpawnStageDispositionV1, AgentSpawnStageEvidenceV1,
    AgentSpawnStageInputsV1, AgentSpawnWorkspaceLeaseV1, AgentSpawnWorktreePolicyV1,
    AgentTimelineEpochV1, AgentTimelineItemBodyV1, AgentTimelineItemDraftV1, AgentTimelineItemIdV1,
    AgentTimelineLifecycleStateV1 as Lc, AgentTimelineMessageRoleV1 as Role,
    AgentTimelineMutationV1, AgentTimelineStore as _, AgentTurnIdV1, CapabilityIdV1,
    DomainStore as _, OperationEventIdV1, OperationIdV1, ProjectIdV1, ProjectRecordV1,
    ProviderIdV1, ProviderPermissionModeV1, PullRequestEventKindV1, PullRequestEventSubjectV1,
    PullRequestEventV1, PullRequestRefV1, RuntimeKindIdV1, WorkflowSessionGenerationV1,
    WorkspaceIdV1, WorkspaceRecordV1, create_agent_spawn_plan_v1,
};
use dure_app_sqlite::SqliteDomainStore;
use dure_backend_client::local_stream::{LocalStream, connect_to_own};
use dure_control_plane::agent_conversation_api::AgentConversationRuntimeRegistry;
use dure_control_plane::{
    ControlPlaneEndpoint, ServeOptions, prepare_with_agent_conversation_runtimes,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::oneshot;
use tokio::time::timeout;

const REST_AFTER_MS: i64 = 60 * 60 * 1000;
const MAX_AGENTS: usize = 128;
const LEFT_ENDED: &str = "ended_while_backend_was_down";

fn now_ms() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

struct ChatFixture {
    binding: AgentInteractionBindingV1,
    selection: AgentRuntimeSelectionV1,
    seq: i64,
    base_at_ms: i64,
}

impl ChatFixture {
    async fn create(store: &SqliteDomainStore, id: &str, created_at_ms: i64) -> Self {
        let agent_id = AgentIdV1::new(id).unwrap();
        let provider_id = ProviderIdV1::new("codex").unwrap();
        store
            .upsert_agent(&AgentRecordV1 {
                agent_id: agent_id.clone(),
                workspace_id: WorkspaceIdV1::new("ws-unfinished").unwrap(),
                provider_id: provider_id.clone(),
                display_name: id.into(),
                created_at_ms,
                updated_at_ms: created_at_ms,
            })
            .await
            .unwrap();
        let selection = AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            provider_id: provider_id.clone(),
            interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: created_at_ms,
        };
        store
            .initialize_agent_runtime_selection(&selection)
            .await
            .unwrap();
        let binding = AgentInteractionBindingV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: AgentInteractionSessionIdV1::new(format!("int-{id}")).unwrap(),
            agent_id,
            provider_id,
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            provider_conversation_ref: Some(format!("conv-{id}")),
            runtime: AgentProviderRuntimeFenceV1 {
                runtime_generation: "runtime-api".into(),
                provider_epoch: "provider-api".into(),
            },
            timeline_epoch: AgentTimelineEpochV1::new("timeline-api").unwrap(),
            binding_revision: 1,
            history_complete: true,
            created_at_ms,
            updated_at_ms: created_at_ms,
        };
        store.create_agent_interaction(&binding).await.unwrap();
        Self {
            binding,
            selection,
            seq: 0,
            base_at_ms: created_at_ms,
        }
    }

    fn at_ms(&self) -> i64 {
        self.base_at_ms + self.seq
    }

    fn row(&self, id: &str, body: AgentTimelineItemBodyV1) -> AgentTimelineMutationV1 {
        AgentTimelineMutationV1::Append {
            item: AgentTimelineItemDraftV1 {
                item_id: AgentTimelineItemIdV1::new(id).unwrap(),
                turn_id: Some(AgentTurnIdV1::new("turn-1").unwrap()),
                client_message_id: Some(AgentClientMessageIdV1::new("msg-1").unwrap()),
                provider_message_id: None,
                body,
                created_at_ms: self.at_ms(),
            },
        }
    }

    fn msg(&self, id: &str, role: Role, text: &str) -> AgentTimelineMutationV1 {
        self.row(
            id,
            AgentTimelineItemBodyV1::Message {
                role,
                markdown: text.into(),
            },
        )
    }

    fn lc(&self, id: &str, state: Lc) -> AgentTimelineMutationV1 {
        let detail = (state == Lc::TurnFailed).then(|| "provider_error".to_owned());
        self.row(id, AgentTimelineItemBodyV1::Lifecycle { state, detail })
    }

    fn exited(&self, id: &str, reason: &str) -> AgentTimelineMutationV1 {
        self.row(
            id,
            AgentTimelineItemBodyV1::Lifecycle {
                state: Lc::SessionExited,
                detail: Some(json!({ "reason": reason }).to_string()),
            },
        )
    }

    fn ask(&self, id: &str) -> AgentTimelineMutationV1 {
        AgentTimelineMutationV1::PutPending {
            request: AgentPendingRequestDraftV1 {
                request_id: AgentInteractionRequestIdV1::new(id).unwrap(),
                kind: AgentPendingRequestKindV1::Permission,
                turn_id: Some(AgentTurnIdV1::new("turn-1").unwrap()),
                client_message_id: AgentClientMessageIdV1::new("msg-1").unwrap(),
                payload: json!({}),
                created_at_ms: self.at_ms(),
            },
        }
    }

    async fn commit(&mut self, store: &SqliteDomainStore, mutations: Vec<AgentTimelineMutationV1>) {
        self.seq += 1;
        store
            .apply_agent_provider_event(&AgentProviderEventCommitV1 {
                schema_version: 1,
                interaction_session_id: self.binding.interaction_session_id.clone(),
                event: AgentProviderEventIdentityV1 {
                    runtime: self.binding.runtime.clone(),
                    sequence: self.seq,
                },
                source_fingerprint: format!("evt-{}", self.seq),
                recorded_at_ms: self.at_ms(),
                mutations,
            })
            .await
            .unwrap();
    }

    async fn hibernate(&self, store: &SqliteDomainStore, suffix: &str, at_ms: i64) {
        let op = OperationIdV1::new(format!("api-hib-{suffix}")).unwrap();
        let admitted = store
            .admit_deferred_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
                schema_version: 1,
                operation_id: op.clone(),
                idempotency_key: format!("api-hib-key-{suffix}"),
                source: self.selection.clone(),
                source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                    binding: self.binding.clone(),
                },
                source_stop_policy: AgentRuntimeSourceStopPolicyV1::Preserve,
                provider_conversation_ref: AgentProviderConversationPlanV1::from_option(
                    self.binding.provider_conversation_ref.clone(),
                )
                .unwrap(),
                target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
                target_execution_profile: self.selection.execution_profile.clone(),
                target_launch_selection: None,
                workspace_move: None,
                pending_scheduled_prompts: None,
                continues_turn_stopped_by: None,
                target_provider_id: None,
                requested_at_ms: at_ms,
            })
            .await
            .unwrap();
        store
            .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
                schema_version: 1,
                operation_id: op,
                expected_journal_revision: admitted.journal_revision,
                advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
                advanced_at_ms: at_ms,
            })
            .await
            .unwrap();
    }
}

struct ServerHarness {
    _temp: tempfile::TempDir,
    store: SqliteDomainStore,
    endpoint: ControlPlaneEndpoint,
    task: tokio::task::JoinHandle<Result<(), dure_control_plane::ControlPlaneError>>,
}

impl ServerHarness {
    async fn start() -> Self {
        Self::start_with_chats(&[], &[]).await
    }

    async fn start_with_chats(ids: &[&str], resting: &[&str]) -> Self {
        let temp = fixture_files::private_tempdir("dure-unfinished-");
        let root = temp.path().to_path_buf();
        let backend_root = root.join("backend");
        let discovery_root = root.join("hmux-discovery");
        dure_private_files::create_private_directory(&backend_root).unwrap();
        dure_private_files::create_private_directory(&discovery_root).unwrap();
        let hmux = root.join("unused-hmux");
        fixture_executable::write_fixture_executable(&hmux, b"#!/bin/sh\nexit 1\n");

        let database = backend_root.join("application-state.sqlite3");
        let store = SqliteDomainStore::open(&database).await.unwrap();
        store
            .upsert_project(&ProjectRecordV1 {
                project_id: ProjectIdV1::new("proj-unfinished").unwrap(),
                root_path: root.to_string_lossy().into_owned(),
                display_name: "Unfinished".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        store
            .upsert_workspace(&WorkspaceRecordV1 {
                workspace_id: WorkspaceIdV1::new("ws-unfinished").unwrap(),
                project_id: ProjectIdV1::new("proj-unfinished").unwrap(),
                root_path: root.to_string_lossy().into_owned(),
                base_commit_sha: None,
                created_at_ms: 2,
                updated_at_ms: 2,
            })
            .await
            .unwrap();

        for id in ids {
            let mut chat = ChatFixture::create(&store, id, now_ms() - 10_000).await;
            chat.commit(
                &store,
                vec![
                    chat.lc("start", Lc::TurnStarted),
                    chat.msg("answer", Role::Assistant, "All done."),
                    chat.lc("done", Lc::TurnCompleted),
                ],
            )
            .await;
        }
        for id in resting {
            let chat = ChatFixture::create(&store, id, now_ms() - 10_000).await;
            chat.hibernate(&store, id, now_ms() - 1_000).await;
        }
        let prepared = prepare_with_agent_conversation_runtimes(
            ServeOptions {
                home: root,
                hmux_bin: hmux.clone(),
                hmux_runtime_bin: hmux,
                hmux_discovery_root: discovery_root,
                claude_structured_runtime: None,
                launch_executable: None,
                expected_generation: None,
                activation_source_generation: None,
                staged: false,
                person_home: None,
            },
            Arc::new(AgentConversationRuntimeRegistry::default()),
        )
        .await
        .unwrap();
        let (ready_tx, ready_rx) = oneshot::channel();
        let task = tokio::spawn(prepared.serve_with_publication(ready_tx));
        let endpoint = timeout(Duration::from_secs(10), ready_rx)
            .await
            .unwrap()
            .unwrap();
        Self {
            _temp: temp,
            store,
            endpoint,
            task,
        }
    }

    fn envelope(&self, id: &str, op: &str, caps: &[&str], body: Value, persistent: bool) -> Value {
        let mut req = json!({
            "schemaVersion": 1,
            "apiVersion": "dure.backend-transport/v1",
            "kind": "dure.backend.request",
            "requestId": id,
            "operation": op,
            "expected": {
                "backendId": self.endpoint.backend_id,
                "generation": self.endpoint.generation,
                "protocol": { "minimum": { "major": 1, "minor": 0 }, "maximum": { "major": 1, "minor": 0 } },
                "requiredCapabilities": caps
            },
            "body": body
        });
        if persistent {
            req["connection"] = json!({ "mode": "persistent_v1" });
        }
        req
    }

    async fn call(&self, op: &str, body: Value) -> Value {
        let mut stream = connect_to_own(&self.endpoint.socket_path).await.unwrap();
        let capability = match op {
            "agent_runtime.resting.list" => "agent_runtime.resting.list.v1",
            _ => "agent_unfinished.v1",
        };
        let req = self.envelope("req-1", op, &[capability], body, false);
        stream
            .write_all(format!("{req}\n").as_bytes())
            .await
            .unwrap();
        let mut line = String::new();
        let mut reader = BufReader::new(stream);
        timeout(Duration::from_secs(5), reader.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        serde_json::from_str(&line).unwrap()
    }

    async fn subscribe(&self) -> (BufReader<LocalStream>, Value) {
        let mut stream = connect_to_own(&self.endpoint.socket_path).await.unwrap();
        let req = self.envelope(
            "unfinished-sub",
            "agent_unfinished.changes.subscribe",
            &["agent_unfinished.v1", "backend.connection.persistent"],
            json!({ "schemaVersion": 1 }),
            true,
        );
        stream
            .write_all(format!("{req}\n").as_bytes())
            .await
            .unwrap();
        let mut reader = BufReader::new(stream);
        let mut ack = String::new();
        timeout(Duration::from_secs(5), reader.read_line(&mut ack))
            .await
            .unwrap()
            .unwrap();
        (reader, serde_json::from_str(&ack).unwrap())
    }

    async fn list(&self, ids: &[&str]) -> Vec<Value> {
        let resp = self
            .call(
                "agent_unfinished.list",
                json!({ "schemaVersion": 1, "agentIds": ids }),
            )
            .await;
        assert_eq!(resp["kind"], "dure.backend.response", "{resp}");
        resp["result"]["unfinished"].as_array().unwrap().clone()
    }

    async fn dismiss(&self, agent_id: &str, episode: &str) -> bool {
        let resp = self
            .call(
                "agent_unfinished.dismiss",
                json!({ "schemaVersion": 1, "agentId": agent_id, "episode": episode }),
            )
            .await;
        assert_eq!(resp["kind"], "dure.backend.response", "{resp}");
        resp["result"]["changed"].as_bool().unwrap()
    }

    async fn stop(self) {
        let mut stream = connect_to_own(&self.endpoint.socket_path).await.unwrap();
        let req = self.envelope(
            "stop",
            "backend.shutdown",
            &[],
            json!({ "schemaVersion": 2, "mode": "stop" }),
            false,
        );
        stream
            .write_all(format!("{req}\n").as_bytes())
            .await
            .unwrap();
        let mut line = String::new();
        let mut reader = BufReader::new(stream);
        let _ = timeout(Duration::from_secs(5), reader.read_line(&mut line)).await;
        let _ = timeout(Duration::from_secs(10), self.task).await;
        self.store.close().await;
    }
}

#[tokio::test]
async fn list_and_dismiss_respond_while_chats_recover_at_startup() {
    // More Chats than store connections. Recovery publishes changes while
    // the compaction worker is still binding the other conversations.
    let chats: Vec<_> = (0..13).map(|i| format!("chat-{i}")).collect();
    let ids: Vec<_> = chats.iter().map(String::as_str).collect();
    let rests = ["rest-a", "rest-b"];
    let server = ServerHarness::start_with_chats(&ids, &rests).await;
    let (_, resting) = tokio::join!(
        server.list(&ids),
        server.call("agent_runtime.resting.list", json!({ "schemaVersion": 1 })),
    );
    let agents = resting["result"]["agents"].as_array().unwrap();
    assert_eq!(agents.len(), rests.len());
    for (agent, id) in agents.iter().zip(rests) {
        assert_eq!(agent["agentId"], id);
        assert_eq!(agent["name"], id);
        assert!(agent["restingSinceMs"].as_i64().unwrap() > 0);
    }
    assert!(server.dismiss(ids[0], "previous-episode").await);
    server.stop().await;
}

#[tokio::test]
async fn chat_failure_dismissal_subscription_and_validation_work_end_to_end() {
    let server = ServerHarness::start().await;
    let now = now_ms();
    let mut clean = ChatFixture::create(&server.store, "agent-clean", now - 10_000).await;
    let mut failed = ChatFixture::create(&server.store, "agent-fail", now - 10_000).await;

    clean
        .commit(
            &server.store,
            vec![
                clean.msg("c-u", Role::User, "hi"),
                clean.lc("c-s", Lc::TurnStarted),
                clean.msg("c-a", Role::Assistant, "All done."),
                clean.lc("c-done", Lc::TurnCompleted),
            ],
        )
        .await;
    failed
        .commit(
            &server.store,
            vec![
                failed.msg("f-u", Role::User, "fix it"),
                failed.lc("f-s", Lc::TurnStarted),
                failed.msg(
                    "f-a",
                    Role::Assistant,
                    "Started investigating. Blocked on missing env var.",
                ),
                failed.lc("f-fail", Lc::TurnFailed),
            ],
        )
        .await;

    let entries = server
        .list(&["agent-clean", "agent-fail", "agent-fail"])
        .await;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["agentId"], "agent-fail");
    assert_eq!(entries[0]["trigger"], "ended");
    assert_eq!(entries[0]["cause"], "error");
    assert_eq!(entries[0]["lastSentence"], "Blocked on missing env var.");
    let episode = entries[0]["episode"].as_str().unwrap().to_owned();

    let (mut sub_reader, ack) = server.subscribe().await;
    assert_eq!(ack["requestId"], "unfinished-sub");
    assert_eq!(ack["result"], json!({ "schemaVersion": 1 }));

    assert!(server.dismiss("agent-fail", &episode).await);
    let mut event_line = String::new();
    timeout(
        Duration::from_secs(5),
        sub_reader.read_line(&mut event_line),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(
        event_line.contains("agent_unfinished.changes") && event_line.contains("agent-fail"),
        "event was {event_line}"
    );
    drop(sub_reader);

    assert!(!server.dismiss("agent-fail", &episode).await);
    assert!(server.list(&["agent-fail"]).await.is_empty());

    // A later failure starts a new episode that shows up again.
    failed
        .commit(
            &server.store,
            vec![
                failed.lc("f-s2", Lc::TurnStarted),
                failed.lc("f-fail2", Lc::TurnFailed),
            ],
        )
        .await;
    let next = server.list(&["agent-fail"]).await;
    assert_eq!(next.len(), 1);
    assert_ne!(next[0]["episode"].as_str(), Some(episode.as_str()));

    let missing = server
        .call(
            "agent_unfinished.dismiss",
            json!({ "schemaVersion": 1, "agentId": "agent-missing", "episode": "ep-1" }),
        )
        .await;
    assert_eq!(missing["error"]["code"], "agent_unfinished_agent_not_found");

    let too_many: Vec<String> = (0..=MAX_AGENTS).map(|i| format!("agent-{i}")).collect();
    for (op, body) in [
        (
            "agent_unfinished.list",
            json!({ "schemaVersion": 2, "agentIds": ["agent-fail"] }),
        ),
        (
            "agent_unfinished.list",
            json!({ "schemaVersion": 1, "agentIds": [] }),
        ),
        (
            "agent_unfinished.list",
            json!({ "schemaVersion": 1, "agentIds": too_many }),
        ),
        (
            "agent_unfinished.dismiss",
            json!({ "schemaVersion": 1, "agentId": "agent-fail", "episode": "" }),
        ),
        (
            "agent_unfinished.dismiss",
            json!({ "schemaVersion": 1, "agentId": "agent-fail", "episode": "bad\nepisode" }),
        ),
    ] {
        let resp = server.call(op, body).await;
        assert_eq!(
            resp["error"]["code"], "agent_activity_request_invalid",
            "expected invalid for {op}: {resp}"
        );
    }

    server.stop().await;
}

#[tokio::test]
async fn chat_rest_exclusions_and_dismissal_across_hibernate_and_exit() {
    let server = ServerHarness::start().await;
    let now = now_ms();
    let recent = now - 60_000;
    let two_h = now - 2 * REST_AFTER_MS;

    // 1. Canceled turn: not unfinished <1h; Rested + CutOff >=1h.
    let mut cancel_recent = ChatFixture::create(&server.store, "agent-cancel-recent", recent).await;
    cancel_recent
        .commit(
            &server.store,
            vec![
                cancel_recent.msg("cr1", Role::User, "work"),
                cancel_recent.lc("cr2", Lc::TurnStarted),
                cancel_recent.lc("cr3", Lc::TurnCanceled),
            ],
        )
        .await;
    assert!(server.list(&["agent-cancel-recent"]).await.is_empty());

    let mut cancel_old = ChatFixture::create(&server.store, "agent-cancel-old", two_h).await;
    cancel_old
        .commit(
            &server.store,
            vec![
                cancel_old.msg("co1", Role::User, "work"),
                cancel_old.lc("co2", Lc::TurnStarted),
                cancel_old.lc("co3", Lc::TurnCanceled),
            ],
        )
        .await;
    let old_entries = server.list(&["agent-cancel-old"]).await;
    assert_eq!(old_entries.len(), 1);
    assert_eq!(old_entries[0]["trigger"], "rested");
    assert_eq!(old_entries[0]["cause"], "cut_off");
    let cancel_ep = old_entries[0]["episode"].as_str().unwrap().to_owned();

    // Dismissing at rest holds across session exit AND across hibernation.
    assert!(server.dismiss("agent-cancel-old", &cancel_ep).await);
    cancel_old
        .commit(
            &server.store,
            vec![cancel_old.exited("co4", "provider_exited")],
        )
        .await;
    assert!(server.list(&["agent-cancel-old"]).await.is_empty());

    let mut hib_chat = ChatFixture::create(&server.store, "agent-chat-hib", two_h).await;
    hib_chat
        .commit(
            &server.store,
            vec![
                hib_chat.msg("ch1", Role::User, "work"),
                hib_chat.lc("ch2", Lc::TurnStarted),
                hib_chat.lc("ch3", Lc::TurnCanceled),
            ],
        )
        .await;
    let hib_ep = server.list(&["agent-chat-hib"]).await[0]["episode"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(server.dismiss("agent-chat-hib", &hib_ep).await);
    hib_chat
        .hibernate(&server.store, "chat-1", two_h + 100)
        .await;
    assert!(server.list(&["agent-chat-hib"]).await.is_empty());

    // 2. Prompted 0-turn Chat: not unfinished <1h; Rested + NoCompletedTurn >=1h; pending approval excludes it.
    let mut zero_recent = ChatFixture::create(&server.store, "agent-zero-recent", recent).await;
    zero_recent
        .commit(
            &server.store,
            vec![zero_recent.msg("zr1", Role::User, "start")],
        )
        .await;
    assert!(server.list(&["agent-zero-recent"]).await.is_empty());

    let mut zero_old = ChatFixture::create(&server.store, "agent-zero-old", two_h).await;
    zero_old
        .commit(
            &server.store,
            vec![zero_old.msg("zo1", Role::User, "start")],
        )
        .await;
    let zero_entries = server.list(&["agent-zero-old"]).await;
    assert_eq!(zero_entries.len(), 1);
    assert_eq!(zero_entries[0]["trigger"], "rested");
    assert_eq!(zero_entries[0]["cause"], "no_completed_turn");
    zero_old
        .commit(&server.store, vec![zero_old.ask("req-1")])
        .await;
    assert!(server.list(&["agent-zero-old"]).await.is_empty());

    // 3. LEFT_ENDED after completed turn, active goal after TurnFailed, unprompted Chat, and moved Chat epoch are excluded.
    let mut left_ended = ChatFixture::create(&server.store, "agent-left", two_h).await;
    left_ended
        .commit(
            &server.store,
            vec![
                left_ended.msg("l1", Role::User, "hi"),
                left_ended.lc("l2", Lc::TurnStarted),
                left_ended.msg("l3", Role::Assistant, "Done."),
                left_ended.lc("l4", Lc::TurnCompleted),
                left_ended.exited("l5", LEFT_ENDED),
            ],
        )
        .await;

    let mut with_goal = ChatFixture::create(&server.store, "agent-goal", recent).await;
    with_goal
        .commit(
            &server.store,
            vec![
                with_goal.msg("g1", Role::User, "work"),
                with_goal.lc("g2", Lc::TurnStarted),
                with_goal.lc("g3", Lc::TurnFailed),
            ],
        )
        .await;
    server
        .store
        .put_agent_goal(
            &AgentGoalPutRequestV1 {
                schema_version: 1,
                agent_id: with_goal.binding.agent_id.clone(),
                expected_revision: 0,
                idempotency_key: "unfinished-active-goal".into(),
                objective: "Continue overnight".into(),
                status: AgentGoalStatusV1::Active,
                detail: None,
            },
            AgentGoalWriter::Person,
            now,
        )
        .await
        .unwrap();

    let _empty_chat = ChatFixture::create(&server.store, "agent-chat-empty", two_h).await;

    let mut moved_chat = ChatFixture::create(&server.store, "agent-chat-moved", two_h).await;
    moved_chat
        .commit(
            &server.store,
            vec![
                moved_chat.msg("m1", Role::User, "hi"),
                moved_chat.lc("m2", Lc::TurnStarted),
                moved_chat.msg("m3", Role::Assistant, "Done."),
                moved_chat.lc("m4", Lc::TurnCompleted),
            ],
        )
        .await;
    let moved_binding = server
        .store
        .replace_agent_interaction_runtime(&AgentRuntimeReplacementV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: moved_chat.binding.interaction_session_id.clone(),
            expected_binding_revision: moved_chat.binding.binding_revision,
            source: moved_chat.binding.runtime.clone(),
            source_execution_profile: moved_chat.binding.execution_profile.clone(),
            target: AgentProviderRuntimeFenceV1 {
                runtime_generation: "runtime-chat-moved".into(),
                provider_epoch: "provider-chat-moved".into(),
            },
            target_execution_profile: moved_chat.binding.execution_profile.clone(),
            provider_conversation_ref: Some("conv-m-moved".into()),
            replaced_at_ms: moved_chat.at_ms() + 10,
            target_provider_id: None,
        })
        .await
        .unwrap();
    assert_ne!(
        moved_binding.timeline_epoch,
        moved_chat.binding.timeline_epoch
    );

    assert!(
        server
            .list(&[
                "agent-left",
                "agent-goal",
                "agent-chat-empty",
                "agent-chat-moved",
            ])
            .await
            .is_empty()
    );

    server.stop().await;
}

fn run_git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

#[tokio::test]
async fn explicit_stop_reports_only_with_dirty_worktree_and_excludes_pr_merged() {
    let server = ServerHarness::start().await;
    let now = now_ms();
    let git_tmp = tempfile::tempdir().unwrap();
    let origin = git_tmp.path().join("origin.git");
    let repo = git_tmp.path().join("repo");
    let worktree = git_tmp.path().join("wt-dirty");
    std::fs::create_dir_all(&origin).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    run_git(&origin, &["init", "--bare"]);
    run_git(&repo, &["init", "-b", "main"]);
    run_git(
        &repo,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    std::fs::write(repo.join("tracked.txt"), "initial\n").unwrap();
    run_git(&repo, &["add", "tracked.txt"]);
    run_git(&repo, &["commit", "-m", "initial"]);
    run_git(&repo, &["push", "-u", "origin", "main"]);
    let base_sha = run_git(&repo, &["rev-parse", "HEAD"]);
    run_git(
        &repo,
        &[
            "worktree",
            "add",
            "-b",
            "agent/unfinished-dirty",
            worktree.to_str().unwrap(),
            &base_sha,
        ],
    );

    let project_id = ProjectIdV1::new("proj-stop-wt").unwrap();
    let workspace_id = WorkspaceIdV1::new("ws-stop-wt").unwrap();
    let agent_id = AgentIdV1::new("agent-stop-wt").unwrap();
    let provider_id = ProviderIdV1::new("codex").unwrap();
    server
        .store
        .upsert_project(&ProjectRecordV1 {
            project_id: project_id.clone(),
            root_path: repo.to_string_lossy().into_owned(),
            display_name: "StopWT".into(),
            created_at_ms: now,
            updated_at_ms: now,
        })
        .await
        .unwrap();
    server
        .store
        .upsert_workspace(&WorkspaceRecordV1 {
            workspace_id: workspace_id.clone(),
            project_id: project_id.clone(),
            root_path: worktree.to_string_lossy().into_owned(),
            base_commit_sha: Some(base_sha.clone()),
            created_at_ms: now,
            updated_at_ms: now,
        })
        .await
        .unwrap();
    let branch = "agent/unfinished-dirty";
    let spawn_op = OperationIdV1::new("run-stop-wt").unwrap();
    let plan = create_agent_spawn_plan_v1(AgentSpawnPlanDraftV1 {
        schema_version: AGENT_SPAWN_SCHEMA_VERSION_V1,
        operation_id: spawn_op.clone(),
        authority: AgentSpawnAuthorityV1 {
            backend_id: server.endpoint.backend_id.clone(),
            backend_generation: server.endpoint.generation.clone(),
            project_id: project_id.clone(),
            root_id: "root_0123456789abcdef0123456789abcdef".into(),
            repository_id: "repo_fedcba9876543210fedcba9876543210".into(),
        },
        request: AgentSpawnPreviewRequestV1 {
            schema_version: AGENT_SPAWN_SCHEMA_VERSION_V1,
            idempotency_key: "api-stop-wt-spawn".into(),
            project_id,
            provider_id: provider_id.clone(),
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            agent_name: "stopped-wt".into(),
            worktree: AgentSpawnWorktreePolicyV1::Dedicated {
                base_commit_sha: base_sha,
                branch: branch.into(),
                branch_mode: Default::default(),
                checkout_path: None,
            },
            provider_conversation_fork: None,
            provider_conversation_ref: AgentProviderConversationPlanV1::fresh(),
            permission_mode: AgentSpawnPermissionModeV1::Default,
            prompt_digest: None,
            setup_command: None,
            model: None,
            effort: None,
            interaction_preference: None,
            parent: None,
            parent_agent: None,
            parent_client: None,
            send_delivery: None,
            agent_name_supplied: false,
        },
        agent_id: agent_id.clone(),
        workspace_id: workspace_id.clone(),
        launch: AgentSpawnLaunchPlanV1::NativeCli {
            session_id: "sess-stop-wt".into(),
            runtime: AgentSpawnRuntimePlanV1 {
                runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                required_capabilities: vec![CapabilityIdV1::new("session.create").unwrap()],
            },
        },
        provider_launch_defaults: None,
    })
    .unwrap();
    let lease = AgentSpawnWorkspaceLeaseV1::for_dedicated(&workspace_id, branch).unwrap();
    for (seq, body) in [
        (
            1,
            AgentSpawnJournalEventBodyV1::Planned {
                plan: Box::new(plan.clone()),
            },
        ),
        (
            2,
            AgentSpawnJournalEventBodyV1::StagePrepared {
                attempt: 1,
                inputs: AgentSpawnStageInputsV1::Worktree {
                    workspace_id: plan.workspace_id.clone(),
                    project_root_id: plan.authority.root_id.clone(),
                    repository_id: plan.authority.repository_id.clone(),
                    policy: plan.request.worktree.clone(),
                },
            },
        ),
        (
            3,
            AgentSpawnJournalEventBodyV1::StageCommitted {
                attempt: 1,
                evidence: AgentSpawnStageEvidenceV1::Worktree {
                    workspace_id: plan.workspace_id.clone(),
                    disposition: AgentSpawnStageDispositionV1::CreatedDureOwned,
                    lease: Some(lease),
                },
            },
        ),
        (
            4,
            AgentSpawnJournalEventBodyV1::StagePrepared {
                attempt: 1,
                inputs: AgentSpawnStageInputsV1::RuntimeLaunch {
                    agent_id: plan.agent_id.clone(),
                    workspace_id: plan.workspace_id.clone(),
                    session_id: "sess-stop-wt".into(),
                    runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                    provider_id: plan.request.provider_id.clone(),
                    provider_conversation_fork: plan.request.provider_conversation_fork.clone(),
                    provider_conversation_ref: plan.request.provider_conversation_ref.clone(),
                    permission_mode: plan.request.permission_mode.clone(),
                    setup_command: None,
                    model: None,
                    effort: None,
                },
            },
        ),
        (
            5,
            AgentSpawnJournalEventBodyV1::StageCommitted {
                attempt: 1,
                evidence: AgentSpawnStageEvidenceV1::RuntimeLaunch {
                    launch_idempotency_key: Some("spawn-runtime:run-stop-wt".into()),
                    session: WorkflowSessionGenerationV1 {
                        session_id: "sess-stop-wt".into(),
                        workspace_id: plan.workspace_id.as_str().into(),
                        provider_id: plan.request.provider_id.clone(),
                        runner_principal: "runner".into(),
                        runner_instance: "inst".into(),
                        channel_epoch: "1".into(),
                        host_instance_id: "host".into(),
                        terminal_epoch: "ep-stop-wt".into(),
                    },
                    initial_prompt_accepted: false,
                    startup_gate: None,
                },
            },
        ),
        (6, AgentSpawnJournalEventBodyV1::Succeeded),
    ] {
        server
            .store
            .append_agent_spawn_event(&AgentSpawnJournalEventV1 {
                event_id: OperationEventIdV1::new(format!("ev-stop-wt-{seq}")).unwrap(),
                operation_id: spawn_op.clone(),
                sequence: seq,
                plan_token: plan.plan_token.clone(),
                body,
                recorded_at_ms: now + i64::from(seq),
            })
            .await
            .unwrap();
    }
    server
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            workspace_id,
            provider_id: provider_id.clone(),
            display_name: "Stopped".into(),
            created_at_ms: now,
            updated_at_ms: now,
        })
        .await
        .unwrap();
    let selection = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        provider_id: provider_id.clone(),
        interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        permission_mode: ProviderPermissionModeV1::Default,
        model: None,
        effort: None,
        revision: 1,
        selected_by_operation_id: None,
        updated_at_ms: now,
    };
    server
        .store
        .initialize_agent_runtime_selection(&selection)
        .await
        .unwrap();
    let binding = AgentInteractionBindingV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: AgentInteractionSessionIdV1::new("int-stop-wt").unwrap(),
        agent_id: agent_id.clone(),
        provider_id,
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        provider_conversation_ref: Some("conv-stop-wt".into()),
        runtime: AgentProviderRuntimeFenceV1 {
            runtime_generation: "runtime-stop".into(),
            provider_epoch: "provider-stop".into(),
        },
        timeline_epoch: AgentTimelineEpochV1::new("timeline-stop").unwrap(),
        binding_revision: 1,
        history_complete: true,
        created_at_ms: now,
        updated_at_ms: now,
    };
    server
        .store
        .create_agent_interaction(&binding)
        .await
        .unwrap();
    let close = server
        .store
        .admit_agent_runtime_close(&AgentRuntimeCloseIntentV1 {
            schema_version: AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1,
            operation_id: OperationIdV1::new("api-stop-wt").unwrap(),
            idempotency_key: "api-stop-wt-key".into(),
            source: selection,
            source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding },
            stopped_transition: None,
            requested_at_ms: now,
        })
        .await
        .unwrap();
    server
        .store
        .advance_agent_runtime_close(&AgentRuntimeCloseAdvanceRequestV1 {
            schema_version: 1,
            operation_id: close.intent.operation_id,
            expected_journal_revision: close.journal_revision,
            advance: AgentRuntimeCloseAdvanceV1::Stopped,
            advanced_at_ms: now,
        })
        .await
        .unwrap();

    // Clean dedicated worktree -> not unfinished.
    assert!(server.list(&["agent-stop-wt"]).await.is_empty());

    // Tracked uncommitted edit -> trigger: stopped, cause: null, 1 uncommitted file.
    std::fs::write(worktree.join("tracked.txt"), "changed-by-agent\n").unwrap();
    let dirty = server.list(&["agent-stop-wt"]).await;
    assert_eq!(dirty.len(), 1);
    assert_eq!(dirty[0]["trigger"], "stopped");
    assert!(dirty[0]["cause"].is_null());
    assert_eq!(dirty[0]["worktree"]["uncommittedFiles"], 1);
    assert_eq!(dirty[0]["worktree"]["unpushedCommits"], 0);

    // Committing without pushing -> 1 unpushed commit on branch.
    run_git(&worktree, &["add", "tracked.txt"]);
    run_git(&worktree, &["commit", "-m", "agent commit"]);
    let unpushed = server.list(&["agent-stop-wt"]).await;
    assert_eq!(unpushed.len(), 1);
    assert_eq!(unpushed[0]["worktree"]["uncommittedFiles"], 0);
    assert_eq!(unpushed[0]["worktree"]["unpushedCommits"], 1);
    assert_eq!(unpushed[0]["worktree"]["branch"], "agent/unfinished-dirty");

    // Recording pr.merged excludes the agent completely.
    server
        .store
        .record_pull_request_events(&[PullRequestEventV1::observed(
            PullRequestEventKindV1::Merged,
            PullRequestRefV1 {
                repository: "example/repo".into(),
                number: 42,
                url: "https://github.com/example/repo/pull/42".into(),
                head_branch: "agent/unfinished-dirty".into(),
            },
            PullRequestEventSubjectV1 {
                agent_id,
                run: OperationIdV1::new("run-stop-wt").unwrap(),
            },
            now,
            now,
        )])
        .await
        .unwrap();
    assert!(server.list(&["agent-stop-wt"]).await.is_empty());

    server.stop().await;
}
