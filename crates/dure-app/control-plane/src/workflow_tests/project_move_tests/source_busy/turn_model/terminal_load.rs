use super::*;
use crate::agent_compaction::{read, report_current_for_test};
use crate::workflow_tests::child_result_delivery_tests::{
    ChatConversation, RecordingCommands, move_child_to_chat_at,
};
use std::io::Write;

fn input(provider: &str, at: i64, text: &str) -> Value {
    let timestamp = chrono::DateTime::from_timestamp_millis(at)
        .unwrap()
        .to_rfc3339();
    if provider == "claude" {
        json!({"type":"user","uuid":format!("prompt-{at}"),"timestamp":timestamp,
            "message":{"role":"user","content":text}})
    } else {
        json!({"type":"event_msg","timestamp":timestamp,
            "payload":{"type":"user_message","message":text}})
    }
}

fn append(root: &TempDir, provider: &str, lines: &[Value]) {
    if provider == "claude" {
        append_records(root.path(), lines);
    } else {
        let path = root
            .path()
            .join(format!(".codex/sessions/rollout-{CONVERSATION}.jsonl"));
        let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
        for line in lines {
            writeln!(file, "{line}").unwrap();
        }
    }
}

#[tokio::test]
async fn terminal_load_counts_turn_inputs_once_and_remembers_the_notice() {
    for provider in ["claude", "codex"] {
        let (root, _destination, mut state, _) =
            setup_provider_mode(vec![], provider, AgentInteractionProfileV1::NativeCli).await;
        write_restart_inspection(
            &mut state,
            provider,
            json!({"activity":"working"}),
            false,
            None,
        );
        let deliverer = FakePromptDeliverer::new([DeliveryOutcome::Succeed]);
        state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
        let id = AgentIdV1::new("coordinator-1").unwrap();
        let now = crate::now_ms().unwrap() - 1000;
        let body = json!({"schemaVersion":1,"agentId":id,"dayStartMs":now});
        let mut lines: Vec<_> = (0..45).map(|n| {
            let text = match n {
                0..30 => "[dure send · from planner · label ops] check",
                30..40 => "builder finished a turn\n\nYour child Run **builder** finished a turn and is waiting for more work.",
                _ => "Go",
            };
            input(provider, now + n, text)
        }).collect();
        lines.push(lines[0].clone());
        append(&root, provider, &lines);
        let load = &read(&state, &body).await.unwrap()["load"];
        assert_eq!(load["messageCount"], 45, "{provider}: {load}");
        assert!(load.get("line").is_none());
        report_current_for_test(&state, &id).await;
        assert!(deliverer.requests().is_empty());
        append(
            &root,
            provider,
            &[input(
                provider,
                now + 45,
                "Dure inbox message: abc123\nRead and acknowledge it with the installed dure-orchestration tools.",
            )],
        );
        let load = &read(&state, &body).await.unwrap()["load"];
        assert_eq!(load["messageCount"], 46);
        assert_eq!(load["line"], "messages");
        assert_eq!(
            load["senders"],
            json!([{"kind":"agent","name":"planner","count":30},
            {"kind":"agent","name":"builder","count":10}])
        );
        report_current_for_test(&state, &id).await;
        let notice = &deliverer.requests()[0].handoff;
        assert!(notice.contains(
            "you got 46 messages: 30 from planner, 10 from builder and 6 with no sender named."
        ));
        append(
            &root,
            provider,
            &[
                input(provider, now + 46, notice),
                input(provider, now + 47, "Next"),
            ],
        );
        state.compactions = Default::default();
        state.typed_messages = Default::default();
        let again = &read(&state, &body).await.unwrap()["load"];
        assert_eq!(again["messageCount"], 47);
        assert_eq!(again["toldAgent"], true);
        report_current_for_test(&state, &id).await;
        assert_eq!(deliverer.requests().len(), 1);
    }
}

#[tokio::test]
async fn terminal_load_leaves_a_draft_alone_and_retries_in_a_running_turn() {
    use crate::agent_compaction::checks::{draft_refusal, running_again};
    for provider in ["claude", "codex"] {
        let (root, _destination, mut state, _) =
            setup_provider_mode(vec![], provider, AgentInteractionProfileV1::NativeCli).await;
        let now = crate::now_ms().unwrap() - 360_000;
        let id = AgentIdV1::new("coordinator-1").unwrap();
        let body = json!({"schemaVersion":1,"agentId":id,"dayStartMs":now});
        let busy = json!({"activity":"working"});
        write_restart_inspection(&mut state, provider, busy.clone(), true, None);
        let deliverer = FakePromptDeliverer::new([
            DeliveryOutcome::Fail("hmux_input_draft_pending", false),
            DeliveryOutcome::Succeed,
        ]);
        state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
        let lines: Vec<_> = (0..46).map(|n| input(provider, now + n, "Go")).collect();
        append(&root, provider, &lines);
        assert_eq!(
            read(&state, &body).await.unwrap()["load"]["line"],
            "messages"
        );
        draft_refusal(&state, &id).await;
        assert_eq!(
            read(&state, &body).await.unwrap()["load"]["toldAgent"],
            false
        );
        assert_eq!(deliverer.requests().len(), 1);
        write_restart_inspection(&mut state, provider, busy, false, None);
        running_again(&state, &id).await;
        let requests = deliverer.requests();
        assert_eq!(requests.len(), 2);
        assert!(
            requests[1]
                .handoff
                .contains("you got 46 messages. Every step")
        );
        assert_eq!(
            requests[0].delivery_idempotency_key,
            requests[1].delivery_idempotency_key
        );
        assert!(requests.iter().all(|r| matches!(&r.intent,
            dure_app::WorkflowPromptDeliveryIntentV1::AgentMessage {provider_conversation_id, ..}
                if provider_conversation_id == CONVERSATION)));
        assert_eq!(
            read(&state, &body).await.unwrap()["load"]["toldAgent"],
            true
        );
    }
}

#[tokio::test]
async fn terminal_load_follows_codex_compactions_without_inventing_a_duration() {
    let (root, _destination, mut state, _) =
        setup_provider_mode(vec![], "codex", AgentInteractionProfileV1::NativeCli).await;
    make_fixture_mutation_authority(&mut state);
    write_restart_inspection(
        &mut state,
        "codex",
        json!({"activity":"working"}),
        false,
        None,
    );
    let deliverer = FakePromptDeliverer::new([DeliveryOutcome::Succeed]);
    state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
    let now = crate::now_ms().unwrap() - 1000;
    let stop = |n: i64| {
        json!({"type":"compacted","timestamp":boundary(now+n, 0)["timestamp"],
        "payload":{"message":"summary","replacement_history":[]}})
    };
    append(&root, "codex", &(0..5).map(stop).collect::<Vec<_>>());
    let state = Arc::new(state);
    let mut feed = state.agent_runtime_changes.feed();
    let worker = tokio::spawn(crate::agent_compaction::run_loop(state.clone()));
    let timeout = std::time::Duration::from_secs(8);
    tokio::time::timeout(timeout, feed.next())
        .await
        .unwrap()
        .unwrap();
    assert!(deliverer.requests().is_empty());
    append(&root, "codex", &[stop(5)]);
    tokio::time::timeout(timeout, async {
        while deliverer.requests().is_empty() {
            feed.next().await.unwrap();
        }
    })
    .await
    .unwrap();
    worker.abort();
    let notices = deliverer.requests();
    assert_eq!(notices.len(), 1);
    assert!(
        notices[0]
            .handoff
            .contains("you compacted 6 times. Every step")
    );
}

#[tokio::test]
async fn terminal_load_when_a_follow_is_refused_uses_the_cached_path_on_a_host_event() {
    let (root, _destination, state) = claude_agent(None).await;
    let now = crate::now_ms().unwrap() - 1000;
    let id = AgentIdV1::new("coordinator-1").unwrap();
    let body = json!({"schemaVersion":1,"agentId":id,"dayStartMs":now});
    read(&state, &body).await.unwrap();
    let path = root.path().join("cached.jsonl");
    let mut file = fs::File::create(&path).unwrap();
    for n in 0..46 {
        writeln!(file, "{}", input("claude", now + n, "Hello")).unwrap();
    }
    crate::agent_compaction::checks::without_watch(&state, &id, path).await;
}

#[tokio::test]
async fn terminal_load_switches_message_sources_without_resetting_the_episode() {
    use crate::agent_compaction::checks::check_message_episode;
    for provider in ["claude", "codex"] {
        let (root, _destination, mut state, _) =
            setup_provider_mode(vec![], provider, AgentInteractionProfileV1::NativeCli).await;
        write_restart_inspection(&mut state, provider, json!({}), false, None);
        let now = crate::now_ms().unwrap() - 1000;
        let lines: Vec<_> = (0..46).map(|n| input(provider, now + n, "Go")).collect();
        append(&root, provider, &lines);
        let id = AgentIdV1::new("coordinator-1").unwrap();
        let key = check_message_episode(&state, &id, None).await;
        let binding = move_child_to_chat_at(&state, &id, Some(now + 100), None).await;
        check_message_episode(&state, &id, Some(&key)).await;
        move_to_terminal(&state, &binding, now + 200).await;
        check_message_episode(&state, &id, Some(&key)).await;
    }
}

async fn deliver_to_chat(
    state: &ServiceState,
    id: &AgentIdV1,
    count: usize,
) -> Arc<RecordingCommands> {
    let binding = state
        .agent_conversations
        .service()
        .binding_for_agent(id)
        .await
        .unwrap()
        .unwrap();
    let commands = Arc::new(RecordingCommands::default());
    state
        .agent_conversation_runtimes
        .register(binding.clone(), commands.clone())
        .unwrap();
    let mut chat = ChatConversation {
        binding,
        sequence: 0,
    };
    chat.commit(
        state,
        vec![
            chat.message("first", dure_app::AgentTimelineMessageRoleV1::User, "Work"),
            chat.lifecycle(
                "started",
                dure_app::AgentTimelineLifecycleStateV1::TurnStarted,
            ),
        ],
    )
    .await;
    send_to_chat(state, &chat.binding, 0..count).await;
    commands
}

async fn send_to_chat(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    range: std::ops::Range<usize>,
) {
    for n in range {
        let intent = crate::agent_inbox::input_intent(
            binding,
            format!("dure-send-{n}"),
            "[dure send · from editor] Review".into(),
        )
        .unwrap();
        state
            .agent_conversations
            .deliver_input(&intent, None)
            .await
            .unwrap();
    }
}

async fn move_to_terminal(state: &ServiceState, binding: &AgentInteractionBindingV1, at_ms: i64) {
    let source = state
        .store
        .agent_runtime_selection(&binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    let admitted = state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: OperationIdV1::new("chat-to-terminal").unwrap(),
            idempotency_key: "chat-to-terminal".into(),
            source: source.clone(),
            source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                binding: binding.clone(),
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                CONVERSATION,
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            target_execution_profile: source.execution_profile,
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: at_ms,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();
    commit_to_a_terminal(state, &admitted).await;
}

#[tokio::test]
async fn terminal_load_counts_the_terminal_between_two_chat_periods() {
    for provider in ["claude", "codex"] {
        let (root, _destination, mut state, _) = setup_provider_mode(
            vec![],
            provider,
            AgentInteractionProfileV1::StructuredProtocol,
        )
        .await;
        let id = AgentIdV1::new("coordinator-1").unwrap();
        let binding = state
            .agent_conversations
            .service()
            .binding_for_agent(&id)
            .await
            .unwrap()
            .unwrap();
        let body =
            json!({"schemaVersion":1,"agentId":id,"dayStartMs":crate::now_ms().unwrap()-60_000});
        let commands = deliver_to_chat(&state, &id, 1).await;
        assert_eq!(
            read(&state, &body).await.unwrap()["load"]["messageCount"],
            1
        );
        let start = crate::now_ms().unwrap();
        move_to_terminal(&state, &binding, start).await;
        let prompts: Vec<_> = (0..44)
            .map(|n| {
                let mut prompt = input(provider, start, &format!("task {n}"));
                prompt["uuid"] = json!(format!("work-{n}"));
                prompt
            })
            .collect();
        append(&root, provider, &prompts);
        let back = start + 1;
        assert_eq!(
            read(&state, &body).await.unwrap()["load"]["messageCount"],
            45
        );
        move_child_to_chat_at(&state, &id, Some(back), Some(binding.clone())).await;
        append(&root, provider, &[input(provider, back, "Chat echo")]);
        send_to_chat(&state, &binding, 1..6).await;
        for restart in [false, true] {
            if restart {
                state.compactions = Default::default();
            }
            let load = &read(&state, &body).await.unwrap()["load"];
            assert_eq!(load["messageCount"], 50, "{provider} restart={restart}");
            assert_eq!(load["toldAgent"], restart);
            report_current_for_test(&state, &id).await;
            assert_eq!(commands.steered().len(), 7);
        }
    }
}

/// A terminal that was started again names an operation of its own, which is no
/// move. What the Chat before it got stays counted once.
#[tokio::test]
async fn terminal_load_counts_a_chat_once_after_its_terminal_was_started_again() {
    for provider in ["claude", "codex"] {
        let (root, _destination, mut state, _) = setup_provider_mode(
            vec![],
            provider,
            AgentInteractionProfileV1::StructuredProtocol,
        )
        .await;
        let id = AgentIdV1::new("coordinator-1").unwrap();
        let binding = state
            .agent_conversations
            .service()
            .binding_for_agent(&id)
            .await
            .unwrap()
            .unwrap();
        deliver_to_chat(&state, &id, 20).await;
        let start = crate::now_ms().unwrap() + 1;
        let echoes: Vec<_> = (0..20)
            .map(|n| {
                let mut echo = input(provider, start - 1, &format!("Chat echo {n}"));
                echo["uuid"] = json!(format!("echo-{n}"));
                echo
            })
            .collect();
        append(&root, provider, &echoes);
        move_to_terminal(&state, &binding, start).await;
        let prompts: Vec<_> = (0..10).map(|n| input(provider, start + n, "Go")).collect();
        append(&root, provider, &prompts);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let body = json!({"schemaVersion":1,"agentId":id,"dayStartMs":start-60_000});
        let count = async |state: &ServiceState| {
            read(state, &body).await.unwrap()["load"]["messageCount"].clone()
        };
        assert_eq!(count(&state).await, 30, "{provider}");
        let pool = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&state.descriptor.database_path)
                .foreign_keys(false),
        )
        .await
        .unwrap();
        let updated = sqlx::query(
            "UPDATE agent_runtime_selections SET revision = revision + 1, \
             selected_by_operation_id = 'terminal-again', \
             selection_json = json_set(selection_json, '$.revision', revision + 1, \
             '$.selectedByOperationId', 'terminal-again')",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(updated.rows_affected(), 1);
        pool.close().await;
        assert_eq!(count(&state).await, 30, "{provider} started again");
        state.compactions = Default::default();
        assert_eq!(count(&state).await, 30, "{provider} after a restart");
    }
}

#[tokio::test]
async fn terminal_load_keeps_only_pre_chat_inputs_across_a_move_and_restart() {
    for provider in ["claude", "codex"] {
        for moved in [false, true] {
            let mode = if moved {
                AgentInteractionProfileV1::NativeCli
            } else {
                AgentInteractionProfileV1::StructuredProtocol
            };
            let (root, _destination, mut state, _) =
                setup_provider_mode(vec![], provider, mode).await;
            let id = AgentIdV1::new("coordinator-1").unwrap();
            let now = crate::now_ms().unwrap() - 60_000;
            let body = json!({"schemaVersion":1,"agentId":id,"dayStartMs":now});
            let lines: Vec<_> = (0..40)
                .map(|n| input(provider, now + n, "[dure send · from planner] Go"))
                .collect();
            append(&root, provider, &lines);
            if moved {
                write_restart_inspection(
                    &mut state,
                    provider,
                    json!({"activity":"working"}),
                    false,
                    None,
                );
                assert_eq!(
                    read(&state, &body).await.unwrap()["load"]["messageCount"],
                    40
                );
                move_child_to_chat_at(&state, &id, Some(now + 1000), None).await;
            }
            let commands = deliver_to_chat(&state, &id, 20).await;
            let binding = state
                .agent_conversations
                .service()
                .binding_for_agent(&id)
                .await
                .unwrap()
                .unwrap();
            let (_, deliveries) = state
                .store
                .delivered_inputs(&binding, 0, now)
                .await
                .unwrap();
            let first = deliveries.iter().map(|input| input.at_ms).min().unwrap();
            append(
                &root,
                provider,
                &[input(provider, first - 4, "First Chat input")],
            );
            let after = crate::now_ms().unwrap();
            let echoes: Vec<_> = (0..20)
                .map(|n| input(provider, after, &format!("Chat echo {n}")))
                .collect();
            append(&root, provider, &echoes);
            for restart in [false, true] {
                if restart {
                    state.compactions = Default::default();
                }
                let load = &read(&state, &body).await.unwrap()["load"];
                assert_eq!(
                    load["messageCount"],
                    if moved { 60 } else { 20 },
                    "{provider} moved={moved} restart={restart}"
                );
                assert_eq!(load["line"] == "messages", moved);
                assert_eq!(load["toldAgent"], moved && restart);
                report_current_for_test(&state, &id).await;
                assert_eq!(commands.steered().len(), if moved { 21 } else { 20 });
            }
        }
    }
}

#[tokio::test]
async fn terminal_load_chat_delivery_does_not_require_a_readable_transcript() {
    for provider in ["claude", "codex"] {
        let (root, _destination, mut state, _) = setup_provider_mode(
            vec![],
            provider,
            AgentInteractionProfileV1::StructuredProtocol,
        )
        .await;
        let id = AgentIdV1::new("coordinator-1").unwrap();
        let commands = deliver_to_chat(&state, &id, 46).await;
        let compressed = root.path().join("archive.jsonl.zst");
        fs::write(&compressed, b"").unwrap();
        for path in [
            root.path().join("missing"),
            compressed,
            root.path().to_owned(),
        ] {
            state.compactions = Default::default();
            crate::agent_compaction::checks::chat_file(&state, &id, path, 46).await;
            report_current_for_test(&state, &id).await;
            assert_eq!(commands.steered().len(), 47);
        }
    }
}

#[tokio::test]
async fn terminal_load_replays_an_earlier_crossing_after_five_hours() {
    for provider in ["claude", "codex"] {
        let (root, _destination, mut state, _) =
            setup_provider_mode(vec![], provider, AgentInteractionProfileV1::NativeCli).await;
        write_restart_inspection(
            &mut state,
            provider,
            json!({"activity":"working"}),
            false,
            None,
        );
        let now = crate::now_ms().unwrap() - 1000;
        let first = now - 5 * 3_600_000;
        let mut lines: Vec<_> = (0..46).map(|n| input(provider, first + n, "Go")).collect();
        lines.push(input(provider, first + 46, "Dure · coordinator-1\n\nDure: you may have too much to do. In the last 3 hours you got 46 messages: 46 from others."));
        lines.extend((0..46).map(|n| input(provider, now + n, "Go")));
        append(&root, provider, &lines);
        let id = AgentIdV1::new("coordinator-1").unwrap();
        let body = json!({"schemaVersion":1,"agentId":id,"dayStartMs":now});
        let load = &read(&state, &body).await.unwrap()["load"];
        assert_eq!(load["messageCount"], 46);
        assert_eq!(load["line"], "messages");
        assert_eq!(load["toldAgent"], true);
        report_current_for_test(&state, &id).await;
    }
}
