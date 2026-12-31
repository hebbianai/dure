use super::*;
use dure_app::*;
use serde_json::json;
use tokio::time::{Duration, timeout};

use super::conformance_support::*;
use crate::acp_connection_driver::{OPEN_REQUESTS_METHOD, PROMPT_STATUS_METHOD};
use crate::hmux_session_inspection::AgentBusyReason;
use crate::timeline_bridge_test_support::{JsonRpcSocketClient, told_failure, turn_ends};

#[test]
#[ignore = "requires isolated OpenCode, fake LLM, and actual Hmux conformance fixture"]
fn live_opencode_keeps_the_exact_conversation_across_settings_and_reconnect() {
    let root = PathBuf::from(std::env::var_os("DURE_QA_OPENCODE_RUNTIME_ROOT").unwrap());
    let run = |reconnect| {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(exercise(&root, reconnect))
    };
    let (first, descriptor, endpoint) = run(false);
    // Dropping the first Tokio runtime disconnects its control plane, while
    // the Hmux-owned provider process continues serving the same generation.
    let observer = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    observer.block_on(async {
        reqwest::get(std::env::var("DURE_QA_OPENCODE_OFFLINE_RELEASE").unwrap())
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        let (driver, _incoming) = JsonRpcSocketClient::connect(&endpoint, Default::default())
            .await
            .unwrap();
        timeout(Duration::from_secs(120), async {
            loop {
                let message = json!({"clientMessageId": "client-automatic-permission"});
                let status = driver.request(PROMPT_STATUS_METHOD, message).await.unwrap();
                if status["status"] == "answered" {
                    assert_eq!(status["answer"]["result"]["stopReason"], "end_turn");
                    break;
                }
                assert_eq!(status["status"], "pending");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("automatic permission must finish without a connected control plane");
        let open = driver.request(OPEN_REQUESTS_METHOD, json!({})).await;
        assert_eq!(open.unwrap()["requests"], json!([]));
        let decoy = json!({"cwd": root.join("workspace-0"), "mcpServers": []});
        driver.request("session/new", decoy).await.unwrap();
    });
    // The driver serves one connection, which ends with its runtime.
    drop(observer);
    let (reconnected, observed, _) = run(true);
    assert_eq!(first, reconnected);
    assert_eq!(descriptor.host_instance_id, observed.host_instance_id);
    assert_eq!(descriptor.session_id, observed.session_id);
}

/// The fixture model at low effort, with approvals asked for.
fn fixture_settings() -> ProviderTurnSettings {
    ProviderTurnSettings::new(
        ProviderPermissionModeV1::Default,
        Some(AgentSpawnModelSelectionV1::parse("fixture/fixture-model").unwrap()),
        Some(AgentSpawnEffortSelectionV1::parse("low").unwrap()),
    )
}

async fn exercise(
    root: &Path,
    reconnect: bool,
) -> (AgentInteractionBindingV1, SessionDescriptor, PathBuf) {
    let (store, service, manager) = fixture(
        root,
        reconnect,
        ManagedProviderKind::OpenCode,
        env_path("DURE_QA_OPENCODE_BIN"),
    )
    .await;
    let agent_id = AgentIdV1::new("agent-opencode-scale-0").unwrap();
    let mut settings = fixture_settings();
    let mut binding = if reconnect {
        let selected = store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .unwrap();
        let binding = service.binding_for_agent(&agent_id).await.unwrap().unwrap();
        manager
            .attach_existing_runtime(&selected, &binding)
            .await
            .unwrap()
    } else {
        select_chat(&store, ManagedProviderKind::OpenCode, &agent_id, &settings).await;
        manager
            .open_runtime(open_request(&agent_id, None, &settings))
            .await
            .unwrap()
    };
    if !reconnect {
        for (index, (model, effort, permission)) in [
            (
                "fixture/fixture-alternate",
                "low",
                ProviderPermissionModeV1::Default,
            ),
            (
                "fixture/fixture-alternate",
                "high",
                ProviderPermissionModeV1::Default,
            ),
            (
                "fixture/fixture-alternate",
                "high",
                ProviderPermissionModeV1::SkipPermissions,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let bridge = bridge(&manager, &binding).await;
            let intent = turn_intent(
                &binding,
                &format!("permission-{index}"),
                "DURE_QA_PERMISSION",
            );
            service
                .start_turn(bridge.as_ref(), &intent, None)
                .await
                .unwrap();
            // The first turn makes a new conversation durable.
            binding = service
                .binding(&binding.interaction_session_id)
                .await
                .unwrap()
                .unwrap();
            let conversation = binding.provider_conversation_ref.clone().unwrap();
            let pending = timeout(Duration::from_secs(20), async {
                loop {
                    let page = page(&service, &binding).await;
                    if let Some(request) = page.pending_requests.first() {
                        break request.clone();
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
            .await
            .unwrap();
            for (turn_id, client_message_id) in [
                (
                    AgentTurnIdV1::new("stale-turn").unwrap(),
                    intent.client_message_id.clone(),
                ),
                (
                    intent.turn_id.clone(),
                    AgentClientMessageIdV1::new("stale-client").unwrap(),
                ),
            ] {
                let error = bridge
                    .interrupt_turn(
                        &binding,
                        &AgentInterruptTurnRequestV1 {
                            schema_version: 1,
                            interaction_session_id: binding.interaction_session_id.clone(),
                            runtime: binding.runtime.clone(),
                            turn_id,
                            client_message_id,
                            interrupt_request_id: "stale-interrupt".into(),
                            requested_at_ms: now_ms().unwrap(),
                        },
                    )
                    .await
                    .unwrap_err();
                assert_eq!(error.code, "stale_turn");
            }
            let next = ProviderTurnSettings::new(
                permission,
                Some(AgentSpawnModelSelectionV1::parse(model).unwrap()),
                Some(AgentSpawnEffortSelectionV1::parse(effort).unwrap()),
            );
            // Admission reads the waiting permission before any stop (#2662).
            assert_eq!(
                busy_reason(&manager, &binding).await,
                Some(Some(AgentBusyReason::AttentionRequired))
            );
            let transition = admit(&store, &binding, &next, index).await;
            let error = manager.stop_replacement(&transition).await.unwrap_err();
            assert_eq!(error.kind, ErrorKind::SourceBusy);
            assert_eq!(
                service
                    .binding(&binding.interaction_session_id)
                    .await
                    .unwrap(),
                Some(binding.clone())
            );
            service
                .answer_pending(
                    bridge.as_ref(),
                    &AgentPendingAnswerIntentV1 {
                        schema_version: 1,
                        interaction_session_id: binding.interaction_session_id.clone(),
                        runtime: binding.runtime.clone(),
                        request_id: pending.request.request_id,
                        client_message_id: pending.request.client_message_id,
                        idempotency_key: format!("permission-answer-{index}"),
                        answer: json!({"decision":"allow"}),
                        requested_at_ms: now_ms().unwrap(),
                    },
                )
                .await
                .unwrap();
            wait_completed(&service, &binding, &intent.turn_id).await;
            assert_eq!(busy_reason(&manager, &binding).await, Some(None));
            manager.stop_replacement(&transition).await.unwrap();
            let stopped = advance(
                &store,
                &transition,
                AgentRuntimeTransitionAdvanceV1::SourceStopped,
            )
            .await;
            binding = manager
                .open_replacement_runtime(
                    open_request(&agent_id, Some(conversation.clone()), &next),
                    &stopped,
                    ProviderStateEnvironment::default(),
                )
                .await
                .unwrap();
            let started = advance(
                &store,
                &stopped,
                AgentRuntimeTransitionAdvanceV1::TargetStarted {
                    workspace: None,
                    authority: Box::new(AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                        binding: binding.clone(),
                    }),
                    launch_idempotency_key: None,
                },
            )
            .await;
            advance(&store, &started, AgentRuntimeTransitionAdvanceV1::Committed).await;
            assert_eq!(
                binding.provider_conversation_ref.as_deref(),
                Some(conversation.as_str())
            );
            settings = next;
        }
        let bridge = bridge(&manager, &binding).await;
        let intent = turn_intent(&binding, "automatic-permission", "DURE_QA_PERMISSION");
        service
            .start_turn(bridge.as_ref(), &intent, None)
            .await
            .unwrap();
        let selection = store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(selection.model, settings.model);
        assert_eq!(selection.effort, settings.effort);
        assert_eq!(selection.permission_mode, settings.permission_mode);
    } else {
        let bridge = bridge(&manager, &binding).await;
        let intent = turn_intent(
            &binding,
            "after-reconnect",
            "Continue the same Dure fixture conversation.",
        );
        service
            .start_turn(bridge.as_ref(), &intent, None)
            .await
            .unwrap();
        wait_completed(&service, &binding, &intent.turn_id).await;
        let page = page(&service, &binding).await;
        let users = page
            .rows
            .iter()
            .filter(|row| {
                matches!(
                    row.item.body,
                    AgentTimelineItemBodyV1::Message {
                        role: AgentTimelineMessageRoleV1::User,
                        ..
                    }
                )
            })
            .count();
        assert_eq!(
            users, 5,
            "reattach must not duplicate or replace user messages: {:#?}",
            page.rows
        );
    }
    let slot = manager
        .slots
        .lock()
        .await
        .get(&binding.interaction_session_id)
        .unwrap()
        .clone();
    let descriptor = slot.lock().await.as_ref().unwrap().descriptor.clone();
    let endpoint = slot.lock().await.as_ref().unwrap().files.endpoint.clone();
    if reconnect {
        manager.stop_binding(&binding, false).await.unwrap();
    }
    (binding, descriptor, endpoint)
}

/// A long Terminal Agent's OpenCode conversation moved into Chat: 199 prompts
/// of about 400 KB each and an answered last turn, recorded by OpenCode itself
/// in the same disposable home before the managed runtime attaches to the
/// conversation.
#[test]
#[ignore = "requires isolated OpenCode, fake LLM, and actual Hmux conformance fixture"]
fn live_opencode_opens_a_long_terminal_conversation_in_chat() {
    let root =
        PathBuf::from(std::env::var_os("DURE_QA_OPENCODE_RUNTIME_ROOT").unwrap()).join("long");
    tests::owner_directory(&root);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let (store, service, manager) = fixture(
            &root,
            false,
            ManagedProviderKind::OpenCode,
            env_path("DURE_QA_OPENCODE_BIN"),
        )
        .await;
        let session = record_terminal_conversation(&root.join("workspace-0"), 200).await;
        let agent_id = AgentIdV1::new("agent-opencode-scale-0").unwrap();
        let settings = fixture_settings();
        select_chat(&store, ManagedProviderKind::OpenCode, &agent_id, &settings).await;

        let binding = manager
            .open_runtime(open_request(&agent_id, Some(session.clone()), &settings))
            .await
            .expect("a long Terminal conversation opens in Chat");

        let shown = conversation(&service, &binding).await;
        let all: Vec<_> = (0..200)
            .map(|index| format!("Terminal prompt {index}"))
            .collect();
        assert_eq!(shown, all, "every prompt once, in order");
        timeout(Duration::from_secs(120), async {
            loop {
                let current = service
                    .binding(&binding.interaction_session_id)
                    .await
                    .unwrap()
                    .unwrap();
                assert!(binding.same_runtime_authority(&current));
                if current.history_complete {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the imported history settles on this runtime");
        let bridge = bridge(&manager, &binding).await;

        let intent = turn_intent(
            &binding,
            "after-terminal",
            "Continue after the Terminal history.",
        );
        service
            .start_turn(bridge.as_ref(), &intent, None)
            .await
            .unwrap();
        wait_completed(&service, &binding, &intent.turn_id).await;
        assert_eq!(
            conversation(&service, &binding)
                .await
                .last()
                .map(String::as_str),
            Some("Continue after the Terminal history."),
            "a Chat prompt follows the history"
        );
        manager.stop_binding(&binding, false).await.unwrap();
    });
}

/// The PDF the fixture model asks OpenCode to read. OpenCode attaches the
/// whole file, encoded, to the message, which is then larger than the driver
/// carries.
/// `scripts/qa/opencode-provider-conformance.mjs` asks for the same file.
const LARGE_READ_BYTES: usize = 52_000_000;

/// The ways an OpenCode turn ends, as the fixture model makes it: refused,
/// refused once and then answered when OpenCode retries by itself, over the
/// model's context, after which OpenCode compacts the conversation and goes on
/// with the same turn, and stopped while the model holds its answer. Only the
/// refused turn is a failure the person is told of.
#[test]
#[ignore = "requires isolated OpenCode, fake LLM, and actual Hmux conformance fixture"]
fn live_opencode_tells_only_a_turn_it_gave_up_on_as_a_failure() {
    let root =
        PathBuf::from(std::env::var_os("DURE_QA_OPENCODE_RUNTIME_ROOT").unwrap()).join("ends");
    tests::owner_directory(&root);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let (store, service, manager) = fixture(
            &root,
            false,
            ManagedProviderKind::OpenCode,
            env_path("DURE_QA_OPENCODE_BIN"),
        )
        .await;
        let agent = AgentIdV1::new("agent-opencode-scale-0").unwrap();
        let chat = fixture_settings();
        select_chat(&store, ManagedProviderKind::OpenCode, &agent, &chat).await;
        let mut binding = manager
            .open_runtime(open_request(&agent, None, &chat))
            .await
            .unwrap();
        for (prompt, stop_after, end, told) in [
            // OpenCode names no HTTP status, so the reason stays general.
            ("DURE_QA_REFUSED", None, "TurnFailed provider_error", true),
            ("DURE_QA_RETRIED", None, "TurnCompleted", false),
            ("DURE_QA_OVERFLOW", None, "TurnCompleted", false),
            (
                "DURE_QA_STOPPED",
                Some(Duration::ZERO),
                "TurnCanceled",
                false,
            ),
        ] {
            let page = end_turn(&manager, &service, &binding, prompt, stop_after).await;
            // The first turn makes a new conversation durable.
            binding = page.binding.clone();
            assert_eq!(
                turn_ends(&page).last().map(String::as_str),
                Some(end),
                "{prompt}"
            );
            assert_eq!(told_failure(&page).is_some(), told, "{prompt}");
        }
        let page = page(&service, &binding).await;
        let ends = turn_ends(&page);
        println!("OpenCode turns ended: {ends:?}");
        assert_eq!(ends.len(), 4, "each turn ends once");
        let answers: Vec<_> = page
            .rows
            .iter()
            .filter_map(|row| match &row.item.body {
                AgentTimelineItemBodyV1::Message {
                    role: AgentTimelineMessageRoleV1::Assistant,
                    markdown,
                } => Some(markdown.as_str()),
                _ => None,
            })
            .collect();
        // OpenCode marks no compaction over ACP, so its summary is a reply.
        assert_eq!(
            answers, ["Dure OpenCode fixture answer."; 3],
            "the retry, the compaction's summary and what follows it"
        );
        assert!(
            page.rows.iter().any(|row| matches!(
                &row.item.body,
                AgentTimelineItemBodyV1::Error { message, .. }
                    if message == "The fixture key is invalid."
            )),
            "the refusal in the provider's own words"
        );
        manager.stop_binding(&binding, false).await.unwrap();
    });
}

/// A Terminal Agent's OpenCode conversation in which the model read a large
/// PDF moves into Chat, and the model reads it again during a Chat turn.
#[test]
#[ignore = "requires isolated OpenCode, fake LLM, and actual Hmux conformance fixture"]
fn live_opencode_reads_a_large_file_in_the_terminal_and_in_chat() {
    let root = PathBuf::from(std::env::var_os("DURE_QA_OPENCODE_RUNTIME_ROOT").unwrap())
        .join("large-read");
    tests::owner_directory(&root);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let (store, service, manager) = fixture(
            &root,
            false,
            ManagedProviderKind::OpenCode,
            env_path("DURE_QA_OPENCODE_BIN"),
        )
        .await;
        let workspace = root.join("workspace-0");
        let mut pdf = b"%PDF-1.4\n".to_vec();
        pdf.resize(LARGE_READ_BYTES, b'A');
        std::fs::write(workspace.join("large-read.pdf"), pdf).unwrap();
        let terminal = Terminal::open(&workspace).await;
        terminal
            .prompt("DURE_QA_LARGE_READ in the Terminal", true)
            .await;
        let session = terminal.close().await;
        let agent_id = AgentIdV1::new("agent-opencode-scale-0").unwrap();
        let settings = fixture_settings();
        select_chat(&store, ManagedProviderKind::OpenCode, &agent_id, &settings).await;
        // Each read's newest state: its result is too long for the driver.
        let reads = |page: &AgentTimelinePageV1| -> Vec<AgentTimelineToolStateV1> {
            let mut reads = std::collections::BTreeMap::new();
            for row in &page.rows {
                if let AgentTimelineItemBodyV1::Tool {
                    tool_call_id,
                    state,
                    ..
                } = &row.item.body
                {
                    reads.insert(tool_call_id.clone(), state.clone());
                }
            }
            reads.into_values().collect()
        };

        let binding = manager
            .open_runtime(open_request(&agent_id, Some(session.clone()), &settings))
            .await
            .expect("the Terminal conversation opens in Chat");

        assert_eq!(
            conversation(&service, &binding).await,
            ["DURE_QA_LARGE_READ in the Terminal"],
            "no boundary row stands in for the message that read the file"
        );
        assert_eq!(
            reads(&page(&service, &binding).await),
            [AgentTimelineToolStateV1::Completed]
        );
        assert!(binding.history_complete);
        let commands = bridge(&manager, &binding).await;
        let intent = turn_intent(&binding, "large-read", "DURE_QA_LARGE_READ in Chat");
        service
            .start_turn(commands.as_ref(), &intent, None)
            .await
            .unwrap();
        wait_completed(&service, &binding, &intent.turn_id).await;
        assert!(
            commands.is_connected(),
            "the turn completes on the same live connection"
        );
        assert_eq!(
            reads(&page(&service, &binding).await),
            [
                AgentTimelineToolStateV1::Completed,
                AgentTimelineToolStateV1::Completed
            ]
        );
        println!("Chat showed the Terminal's large read and completed its own on one connection");
        manager.stop_binding(&binding, false).await.unwrap();
    });
}

/// Records `count` large prompts through a separate OpenCode server, as a
/// person's Terminal session would, and returns its conversation.
async fn record_terminal_conversation(workspace: &Path, count: usize) -> String {
    let terminal = Terminal::open(workspace).await;
    // The fixture model answers only the newest prompt, which ends the
    // Terminal's last turn; asking it about each prompt would send it the
    // whole growing conversation every time.
    for index in 0..count - 1 {
        let input = format!("Terminal prompt {index} {}", "T".repeat(400_000));
        terminal.prompt(&input, false).await;
    }
    let newest = format!("Terminal prompt {}", count - 1);
    terminal.prompt(&newest, true).await;
    terminal.close().await
}

/// A separate OpenCode server, as a person's Terminal session runs one beside
/// Chat's, with one conversation.
struct Terminal {
    server: tokio::process::Child,
    address: String,
    session: String,
}

impl Terminal {
    const PASSWORD: &str = "terminal-fixture-only";

    async fn open(workspace: &Path) -> Self {
        use tokio::io::AsyncBufReadExt;
        let mut server = tokio::process::Command::new(env_path("DURE_QA_OPENCODE_BIN"))
            .args(["serve", "--port", "0", "--hostname", "127.0.0.1"])
            .current_dir(workspace)
            .env("OPENCODE_SERVER_PASSWORD", Self::PASSWORD)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut lines = tokio::io::BufReader::new(server.stdout.take().unwrap()).lines();
        let address = timeout(Duration::from_secs(15), async {
            loop {
                let line = lines.next_line().await.unwrap().unwrap();
                if let Some(address) = line.trim().strip_prefix("opencode server listening on ") {
                    break address.to_owned();
                }
            }
        })
        .await
        .unwrap();
        // The server keeps writing to its output, which stays open and read.
        tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
        let mut terminal = Self {
            server,
            address,
            session: String::new(),
        };
        let created = terminal.post("/session", json!({})).await;
        terminal.session = created["id"].as_str().unwrap().into();
        terminal
    }

    /// Sends `input`, and waits for the fixture model's answer if it gets one.
    async fn prompt(&self, input: &str, answered: bool) {
        let path = format!("/session/{}/message", self.session);
        let parts = json!([{"type": "text", "text": input}]);
        let body = json!({"parts": parts, "noReply": !answered});
        let message = self.post(&path, body).await;
        if answered {
            assert_eq!(message["info"]["finish"], "stop");
        }
    }

    async fn post(&self, path: &str, body: serde_json::Value) -> serde_json::Value {
        let request = reqwest::Client::new()
            .post(format!("{}{path}", self.address))
            .basic_auth("opencode", Some(Self::PASSWORD))
            .header("content-type", "application/json")
            .body(body.to_string());
        let answer = timeout(Duration::from_secs(120), request.send()).await;
        let answer = answer.unwrap().unwrap().error_for_status().unwrap();
        serde_json::from_slice(&answer.bytes().await.unwrap()).unwrap()
    }

    /// Ends the server, and returns the conversation it recorded.
    async fn close(mut self) -> String {
        self.server.kill().await.unwrap();
        self.session
    }
}
