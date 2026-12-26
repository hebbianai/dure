use super::*;
use dure_app::*;
use serde_json::json;
use tokio::time::{Duration, timeout};

use super::conformance_support::*;
use crate::hmux_session_inspection::AgentBusyReason;
use crate::timeline_bridge_test_support::{told_failure, turn_ends};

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
        use crate::opencode_session_client::{OpenCodeSessionClient, SessionId};
        reqwest::get(std::env::var("DURE_QA_OPENCODE_OFFLINE_RELEASE").unwrap())
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        let client = OpenCodeSessionClient::connect(&endpoint, &root.join("workspace-0"))
            .await
            .unwrap();
        let session =
            SessionId::parse(first.provider_conversation_ref.as_deref().unwrap()).unwrap();
        let user = format!("msg_dure_{}", digest("client-automatic-permission"));
        timeout(Duration::from_secs(20), async {
            loop {
                let messages = client.messages(&session).await.unwrap();
                if messages.iter().any(|message| {
                    message
                        .pointer("/info/parentID")
                        .and_then(serde_json::Value::as_str)
                        == Some(user.as_str())
                        && message
                            .pointer("/info/finish")
                            .and_then(serde_json::Value::as_str)
                            == Some("stop")
                }) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("automatic permission must finish without a connected control plane");
        assert!(client.pending(&session).await.unwrap().is_empty());
        client
            .create(&SessionId::parse("ses_dure_newer_decoy").unwrap())
            .await
            .unwrap();
    });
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
    let conversation = binding
        .provider_conversation_ref
        .clone()
        .expect("fresh allocation must be durable");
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
            "reattach must not duplicate or replace user messages"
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

/// A Terminal Agent's OpenCode conversation moved into Chat, longer than one
/// answer of the session client and than the window Chat seeds: 199 prompts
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
        use crate::opencode_session_client::SessionId;
        let (store, service, manager) = fixture(
            &root,
            false,
            ManagedProviderKind::OpenCode,
            env_path("DURE_QA_OPENCODE_BIN"),
        )
        .await;
        let session = SessionId::parse("ses_dure_terminal_history").unwrap();
        record_terminal_conversation(&root.join("workspace-0"), &session, 200).await;
        let agent_id = AgentIdV1::new("agent-opencode-scale-0").unwrap();
        let settings = fixture_settings();
        select_chat(&store, ManagedProviderKind::OpenCode, &agent_id, &settings).await;

        let binding = manager
            .open_runtime(open_request(
                &agent_id,
                Some(session.as_str().into()),
                &settings,
            ))
            .await
            .expect("a long Terminal conversation opens in Chat");

        let shown = conversation(&service, &binding).await;
        assert_eq!(shown[0], "boundary:provider_transcript_window");
        let first = shown[1]
            .strip_prefix("Terminal prompt ")
            .and_then(|index| index.parse::<usize>().ok())
            .unwrap();
        let newest = (first..200)
            .map(|index| format!("Terminal prompt {index}"))
            .collect::<Vec<_>>();
        assert_eq!(
            shown[1..],
            newest,
            "the newest prompts, each once, in order"
        );
        // The window holds the newest 64 MiB of the about 80 MB conversation.
        assert!((1..=40).contains(&first), "window starts at prompt {first}");
        assert!(
            !binding.history_complete,
            "the window leaves the older history out"
        );
        println!("Chat opened with Terminal prompts {first} to 199 behind a history boundary");

        // "Show earlier history" pages back from the boundary through the
        // OpenCode server Chat is attached to, until the session's start.
        let bridge = bridge(&manager, &binding).await;
        let mut before = timeline_rows(&service, &binding)
            .await
            .iter()
            .find_map(|row| row.item.body.transcript_history_start())
            .and_then(|place| u64::try_from(place).ok());
        let mut earlier = Vec::new();
        let mut pages = 0;
        while let Some(cursor) = before {
            let page = bridge.read_history(&binding, cursor, 0).await.unwrap();
            let mut prompts = page["entries"]
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| prompt_words(entry["text"].as_str().unwrap()))
                .collect::<Vec<_>>();
            prompts.extend(earlier);
            earlier = prompts;
            before = page.get("olderCursor").and_then(serde_json::Value::as_u64);
            assert!(before.is_none_or(|older| older < cursor));
            pages += 1;
        }
        assert_eq!(
            earlier,
            (0..first)
                .map(|index| format!("Terminal prompt {index}"))
                .collect::<Vec<_>>(),
            "the earlier prompts, each once, in order, up to the window"
        );
        println!("Show earlier history read Terminal prompts 0 to {first} in {pages} pages");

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
/// whole file, encoded, to the message, so the message and the event that
/// updates its tool part are each over the bound of one record, unless the
/// session client cuts the encoded file.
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
        use crate::opencode_session_client::SessionId;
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
        let session = SessionId::parse("ses_dure_turn_ends").unwrap();
        let (mut server, _, client) = terminal_server(&root.join("workspace-0")).await;
        client.create(&session).await.unwrap();
        server.kill().await.unwrap();
        let binding = manager
            .open_runtime(open_request(&agent, Some(session.as_str().into()), &chat))
            .await
            .unwrap();
        for (prompt, stop_after, end, told) in [
            (
                "DURE_QA_REFUSED",
                None,
                "TurnFailed authentication_failed",
                true,
            ),
            ("DURE_QA_RETRIED", None, "TurnCompleted", false),
            ("DURE_QA_OVERFLOW", None, "TurnCompleted", false),
            // Last, since OpenCode can still be ending a stopped turn when it
            // takes the next prompt, and then ends that one too.
            (
                "DURE_QA_STOPPED",
                Some(Duration::ZERO),
                "TurnCanceled",
                false,
            ),
        ] {
            let page = end_turn(&manager, &service, &binding, prompt, stop_after).await;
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
                } => Some((None, markdown.clone())),
                body => AgentConversationSummaryV1::read(body)
                    .map(|summary| (summary.trigger, summary.markdown)),
            })
            .collect();
        let answer = |compaction| (compaction, "Dure OpenCode fixture answer.".to_owned());
        assert_eq!(
            answers,
            [
                answer(None),
                answer(Some(AgentCompactionTriggerV1::Auto)),
                answer(None)
            ],
            "the retry, the compaction's summary and what follows it"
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
        use crate::opencode_session_client::SessionId;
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
        let session = SessionId::parse("ses_dure_terminal_large_read").unwrap();
        let (mut server, _, client) = terminal_server(&workspace).await;
        client.create(&session).await.unwrap();
        answer_terminal_prompt(
            &client,
            &session,
            "msg_terminal_large_read",
            "DURE_QA_LARGE_READ in the Terminal",
        )
        .await;
        server.kill().await.unwrap();
        let agent_id = AgentIdV1::new("agent-opencode-scale-0").unwrap();
        let settings = fixture_settings();
        select_chat(&store, ManagedProviderKind::OpenCode, &agent_id, &settings).await;
        let reads = |page: &AgentTimelinePageV1| {
            page.rows
                .iter()
                .filter(|row| {
                    matches!(
                        &row.item.body,
                        AgentTimelineItemBodyV1::Tool {
                            name,
                            state: AgentTimelineToolStateV1::Completed,
                            ..
                        } if name == "read"
                    )
                })
                .count()
        };

        let binding = manager
            .open_runtime(open_request(
                &agent_id,
                Some(session.as_str().into()),
                &settings,
            ))
            .await
            .expect("the Terminal conversation opens in Chat");

        assert_eq!(
            conversation(&service, &binding).await,
            ["DURE_QA_LARGE_READ in the Terminal"],
            "no boundary row stands in for the message that read the file"
        );
        assert_eq!(reads(&page(&service, &binding).await), 1);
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
        assert_eq!(reads(&page(&service, &binding).await), 2);
        println!("Chat showed the Terminal's large read and completed its own on one connection");
        manager.stop_binding(&binding, false).await.unwrap();
    });
}

/// Records `count` large prompts in `session` through a separate OpenCode
/// server, as a person's Terminal session of the same conversation would.
async fn record_terminal_conversation(
    workspace: &Path,
    session: &crate::opencode_session_client::SessionId,
    count: usize,
) {
    let (mut server, _, client) = terminal_server(workspace).await;
    client.create(session).await.unwrap();
    // The fixture model answers only the newest prompt, which ends the
    // Terminal's last turn; asking it about each prompt would send it the
    // whole growing conversation every time.
    for index in 0..count - 1 {
        let message = format!("msg_terminal{index:04}");
        let input = format!("Terminal prompt {index} {}", "T".repeat(400_000));
        client
            .record_without_reply(session, &message, &input)
            .await
            .unwrap();
        timeout(Duration::from_secs(20), async {
            while client.message(session, &message).await.unwrap().is_none() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
    }
    let message = format!("msg_terminal{:04}", count - 1);
    answer_terminal_prompt(
        &client,
        session,
        &message,
        &format!("Terminal prompt {}", count - 1),
    )
    .await;
    server.kill().await.unwrap();
}

/// Sends `input` in `session` and waits until the fixture model answered
/// it, as a person's Terminal session of the same conversation would.
async fn answer_terminal_prompt(
    client: &crate::opencode_session_client::OpenCodeSessionClient,
    session: &crate::opencode_session_client::SessionId,
    message: &str,
    input: &str,
) {
    client
        .prompt(session, message, input, None, None)
        .await
        .unwrap();
    timeout(Duration::from_secs(60), async {
        loop {
            // A session the prompt just started may hold no message yet.
            let newest = client.message_pages(session).next().await.unwrap();
            let info = newest
                .and_then(|mut page| page.messages.pop())
                .map(|mut message| message["info"].take());
            if info.is_some_and(|info| info["parentID"] == message && info["finish"] == "stop") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("the fixture model answers the Terminal's newest prompt");
}

#[tokio::test]
#[ignore = "requires isolated OpenCode and fake LLM"]
async fn live_opencode_exact_session_settings_and_reconnect() {
    use crate::opencode_session_client::{OpenCodeSessionClient, SessionId};
    let workspace = env_path("DURE_QA_OPENCODE_RUNTIME_ROOT").join("client");
    std::fs::create_dir(&workspace).unwrap();
    let (_server, port, client) = terminal_server(&workspace).await;
    assert_eq!(client.health().await.unwrap(), "1.18.29");
    let session = SessionId::parse("ses_dure_rust_conformance").unwrap();
    let created = client.create(&session).await.unwrap();
    assert_eq!(client.create(&session).await.unwrap(), created);
    client.session(&session).await.unwrap();
    for (message, model, effort) in [
        ("msg_dure_first", "fixture-model", "low"),
        ("msg_dure_second", "fixture-alternate", "high"),
    ] {
        assert!(client.message(&session, message).await.unwrap().is_none());
        client
            .prompt(
                &session,
                message,
                "한글 입력을 유지하고 같은 대화에서 답해 줘.",
                Some(&AgentSpawnModelSelectionV1::parse(&format!("fixture/{model}")).unwrap()),
                Some(&AgentSpawnEffortSelectionV1::parse(effort).unwrap()),
            )
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let history = client.messages(&session).await.unwrap();
                if let Some(answer) = history.iter().find(|item| {
                    item["info"]["parentID"] == message
                        && item.pointer("/info/time/completed").is_some()
                }) {
                    assert_eq!(answer["info"]["modelID"], model);
                    assert_eq!(answer["info"]["variant"], effort);
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap();
        assert!(client.message(&session, message).await.unwrap().is_some());
    }
    let reconnected =
        OpenCodeSessionClient::new(port, TERMINAL_PASSWORD.into(), &workspace).unwrap();
    assert_eq!(reconnected.messages(&session).await.unwrap().len(), 4);
    assert!(!reconnected.is_busy(&session).await.unwrap());
    reconnected.abort(&session).await.unwrap();
}

const TERMINAL_PASSWORD: &str = "terminal-fixture-only";

/// A separate OpenCode server on `workspace`, as a person's Terminal session
/// runs one beside Chat's, its port, and a client of it.
async fn terminal_server(
    workspace: &Path,
) -> (
    tokio::process::Child,
    u16,
    crate::opencode_session_client::OpenCodeSessionClient,
) {
    use crate::opencode_session_client::OpenCodeSessionClient;
    use tokio::io::AsyncBufReadExt;
    let mut server = tokio::process::Command::new(env_path("DURE_QA_OPENCODE_BIN"))
        .args(["serve", "--port", "0", "--hostname", "127.0.0.1"])
        .current_dir(workspace)
        .env("OPENCODE_SERVER_USERNAME", "opencode")
        .env("OPENCODE_SERVER_PASSWORD", TERMINAL_PASSWORD)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut lines = tokio::io::BufReader::new(server.stdout.take().unwrap()).lines();
    let port = timeout(Duration::from_secs(15), async {
        loop {
            let line = lines.next_line().await.unwrap().unwrap();
            if let Some(port) = crate::opencode_connection_driver::ready_port(line.trim()) {
                break port;
            }
        }
    })
    .await
    .unwrap();
    // The server keeps writing to its output, which stays open and read.
    tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
    let client = OpenCodeSessionClient::new(port, TERMINAL_PASSWORD.into(), workspace).unwrap();
    (server, port, client)
}
